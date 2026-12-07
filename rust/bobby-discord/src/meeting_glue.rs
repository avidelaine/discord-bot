//! Discord side of meeting transcripts (`meeting` holds the logic): `/reunion`, the voice commands, the consent
//! announcements, the voice channel status shown while recording, and the summary sent to whoever started it.

use crate::client::Bot;
use crate::meeting::{Command, Meeting};
use bobby_proto::msg::Voice;
use serenity::all::{ChannelId, CreateAllowedMentions, CreateMessage, UserId};
use std::sync::{Arc, OnceLock};

/// Whisper of the Discord client when it loaded its own (standalone run); the host's shared slot wins otherwise.
pub static LOCAL_STT: OnceLock<Arc<bobby_infer::SttSlot>> = OnceLock::new();

const START: &str = "J'enregistre et je transcris cette réunion pour en faire un compte rendu. \
Si tu ne veux pas être enregistré, dis : Bobby, ne m'enregistre pas.";
const START_TEXT: &str = "🔴 **Compte rendu en cours** : Bobby enregistre et transcrit ce salon vocal pour un compte rendu \
(tout reste sur le PC de Bobby, l'audio est effacé après transcription, le texte gardé 90 jours).\n\
Tu ne veux pas être enregistré ? Dis « Bobby, ne m'enregistre pas » ou tape `/reunion action:sans-moi` : \
ta voix n'est plus écrite nulle part et ce que tu as déjà dit est effacé. `/reunion action:avec-moi` pour revenir.";
const STATUS: &str = "🔴 Compte rendu en cours · /reunion sans-moi pour refuser";

fn stt(bot: &Bot) -> Arc<bobby_infer::SttSlot> {
    if let Some(s) = bot.cfg.shared_stt.clone().or_else(|| LOCAL_STT.get().cloned()) {
        return s;
    }
    // Voice service: its /transcribe (wake gate skipped).
    Arc::new(bobby_infer::SttSlot::loaded(bobby_infer::Stt::Http(bobby_infer::HttpStt::new(&bot.cfg.voice_url))))
}

fn root(bot: &Bot) -> std::path::PathBuf {
    bot.cfg.models_dir.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| ".".into())
}

fn user_channel(bot: &Bot, user: UserId) -> Option<ChannelId> {
    bot.cache.guild(bot.guild)?.voice_states.get(&user)?.channel_id
}

/// Humans (not bots, not Bobby) in a voice channel, with their display names.
fn humans_in(bot: &Bot, ch: ChannelId) -> Vec<(UserId, String)> {
    let me = bot.cache.current_user().id;
    bot.cache
        .guild(bot.guild)
        .map(|g| {
            g.voice_states
                .values()
                .filter(|v| v.channel_id == Some(ch) && v.user_id != me)
                .filter_map(|v| {
                    let m = g.members.get(&v.user_id)?;
                    (!m.user.bot).then(|| (v.user_id, m.display_name().to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn name(bot: &Bot, user: UserId) -> String {
    bot.cache.guild(bot.guild).and_then(|g| g.members.get(&user).map(|m| m.display_name().to_string())).unwrap_or_else(|| user.to_string())
}

pub fn is_bot(bot: &Bot, user: UserId) -> bool {
    bot.cache.guild(bot.guild).and_then(|g| g.members.get(&user).map(|m| m.user.bot)).unwrap_or(false)
}

fn say(bot: &Arc<Bot>, text: &str) {
    crate::speech::say(bot, text.to_string(), "fr".into(), Voice::Bobby, None);
}

async fn post(bot: &Bot, ch: ChannelId, text: &str) {
    let m = CreateMessage::new().content(text).allowed_mentions(CreateAllowedMentions::new());
    if let Err(e) = ch.send_message(&bot.http, m).await {
        eprintln!("[meeting] post failed: {e}");
    }
}

/// The voice channel status (the line under the channel name): needs the "Set Voice Channel Status" permission.
async fn set_status(bot: &Bot, ch: ChannelId, status: &str) {
    let url = format!("https://discord.com/api/v10/channels/{ch}/voice-status");
    let res = reqwest::Client::new().put(url).header("Authorization", format!("Bot {}", bot.cfg.token)).json(&serde_json::json!({ "status": status })).send().await;
    match res {
        Ok(r) if r.status().is_success() => {}
        Ok(r) => eprintln!("[meeting] voice channel status refused: HTTP {} (permission \"Set Voice Channel Status\"?)", r.status()),
        Err(e) => eprintln!("[meeting] voice channel status failed: {e}"),
    }
}

/// Runs a meeting command for `user`; the returned text answers them (slash command reply, or spoken).
pub async fn command(bot: &Arc<Bot>, user: UserId, cmd: Command, text_channel: Option<ChannelId>) -> String {
    let current = bot.meeting.lock().unwrap().clone();
    match (cmd, current) {
        (Command::Start, Some(_)) => "Un compte rendu est déjà en cours.".into(),
        (Command::Start, None) => start(bot, user, text_channel).await,
        (Command::Stop, Some(_)) => {
            stop(bot, true).await;
            "Compte rendu arrêté. Le résumé arrive dans quelques instants.".into()
        }
        (Command::Stop | Command::OptOut | Command::OptIn, None) => "Aucun compte rendu en cours.".into(),
        (Command::OptOut, Some(m)) => {
            m.opt_out(user.get());
            "C'est noté : ta voix n'est plus enregistrée, et ce que tu as dit dans cette réunion est effacé.".into()
        }
        (Command::OptIn, Some(m)) => {
            m.opt_in(user.get());
            "C'est noté : je t'enregistre à nouveau.".into()
        }
    }
}

async fn start(bot: &Arc<Bot>, user: UserId, text_channel: Option<ChannelId>) -> String {
    let Some(ch) = user_channel(bot, user) else { return "Rejoins d'abord le salon vocal de la réunion.".into() };
    let here = match bot.songbird.get(bot.guild) {
        Some(call) => call.lock().await.current_channel().map(|c| ChannelId::new(c.0.get())),
        None => None,
    };
    if here != Some(ch) {
        if let Err(e) = bot.join(ch, user).await {
            return e;
        }
    }
    let people = humans_in(bot, ch);
    let mut hot: Vec<&str> = people.iter().map(|(_, n)| n.as_str()).collect();
    hot.push("Bobby");
    let m = match Meeting::start(&root(bot), user.get(), ch.get(), stt(bot), hot.join(", ")) {
        Ok(m) => m,
        Err(e) => return format!("Impossible de créer le dossier du compte rendu : {e}"),
    };
    for (u, n) in &people {
        m.set_name(u.get(), n);
        m.announce(u.get());
    }
    eprintln!("[meeting] started in {ch} by {} -> {}", name(bot, user), m.dir.display());
    *bot.meeting.lock().unwrap() = Some(m);
    say(bot, START);
    if let Some(t) = text_channel.or_else(|| bot.default_text()) {
        post(bot, t, START_TEXT).await;
    }
    set_status(bot, ch, STATUS).await;
    "Compte rendu lancé.".into()
}

/// Ends the meeting (command, or Bobby leaving voice): announcement, status cleared, then transcript and summary
/// in the background, sent to whoever started it.
pub async fn stop(bot: &Arc<Bot>, speak: bool) {
    let Some(m) = bot.meeting.lock().unwrap().take() else { return };
    if speak {
        say(bot, "J'ai arrêté d'enregistrer. Je prépare le compte rendu.");
    }
    if let Some(t) = bot.default_text() {
        post(bot, t, "⏹️ **Compte rendu terminé** : Bobby n'enregistre plus.").await;
    }
    set_status(bot, ChannelId::new(m.channel), "").await;
    let bot = bot.clone();
    tokio::spawn(async move {
        let llm = bobby_infer::HttpLlm::with_timeout(&bot.cfg.llm_url, std::time::Duration::from_secs(120));
        let r = m.finish(&llm, "Qwen3-4B, local").await;
        eprintln!("[meeting] done: {} lines, drain {} ms, summary {} ms -> {}", r.lines, r.drain_ms, r.summary_ms, r.dir.display());
        send_report(&bot.http, UserId::new(m.starter), &r.dir, &r.summary_md).await;
    });
}

/// DM: the summary as text (cut to Discord's 2 000 characters) with `summary.md` and `transcript.md` attached.
pub async fn send_report(http: &serenity::http::Http, to: UserId, dir: &std::path::Path, summary_md: &str) {
    let mut text: String = summary_md.chars().take(1800).collect();
    if text.len() < summary_md.len() {
        text += "…\n(la suite dans summary.md)";
    }
    let mut msg = CreateMessage::new().content(text).allowed_mentions(CreateAllowedMentions::new());
    for f in ["summary.md", "transcript.md"] {
        match serenity::all::CreateAttachment::path(dir.join(f)).await {
            Ok(a) => msg = msg.add_file(a),
            Err(e) => eprintln!("[meeting] cannot attach {f}: {e}"),
        }
    }
    let sent = match to.create_dm_channel(http).await {
        Ok(dm) => dm.send_message(http, msg).await.map(|_| ()),
        Err(e) => Err(e),
    };
    if let Err(e) = sent {
        eprintln!("[meeting] summary DM failed: {e}");
    }
}

/// On every voice change: someone who joins the recorded channel mid-meeting is told, once.
pub fn on_voice_update(bot: &Arc<Bot>) {
    let Some(m) = bot.meeting.lock().unwrap().clone() else { return };
    let new: Vec<(UserId, String)> = humans_in(bot, ChannelId::new(m.channel)).into_iter().filter(|(u, _)| m.announce(u.get())).collect();
    for (u, n) in new {
        m.set_name(u.get(), &n);
        say(bot, &format!("{n}, ce salon est enregistré pour un compte rendu. Si tu ne veux pas, dis : Bobby, ne m'enregistre pas."));
    }
}

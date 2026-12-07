//! Meeting transcripts: records a voice meeting per speaker, transcribes every sentence with Whisper while the
//! meeting runs, stores it as Markdown + JSON in `_meetings/`, then summarises it (decisions, actions, questions).
//!
//! This file has no Discord in it (the glue is in `meeting_glue`), so `examples/meeting_replay.rs` drives the very
//! same code with synthetic speakers.
//!
//! Privacy rules built in: a speaker who opted out is never written to disk (their open sentence and every line
//! already kept are deleted too); the audio is deleted once transcribed; meetings older than `KEEP_DAYS` are purged.

use bobby_proto::infer::{ChatMsg, Transcribe, Understand};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

/// Silence that ends a meeting sentence: longer than Bobby's 600 ms, people pause mid-thought in meetings.
pub const SILENCE: Duration = Duration::from_millis(900);
/// Longest sentence: a monologue is cut so the timestamps stay useful (Whisper windows are 30 s anyway).
pub const MAX_SENTENCE: Duration = Duration::from_secs(25);
/// Meetings older than this are deleted when a new one starts.
pub const KEEP_DAYS: u64 = 90;
/// Transcript characters per summary call: ~3 000 tokens, fits llama-server's 8 192 context with the answer.
const CHUNK_CHARS: usize = 10_000;

// ---------- capture: per-speaker sentences (pure) ----------

/// One finished sentence of one speaker, ready for Whisper.
#[derive(Debug, Clone)]
pub struct Utterance {
    pub user: u64,
    /// Seconds from the start of the meeting.
    pub start: f64,
    /// 16 kHz mono.
    pub pcm16k: Vec<f32>,
    /// The speaker's opt-out generation when the sentence started (see `Meeting::opt_out`).
    pub epoch: u32,
}

struct Open {
    start: Instant,
    last: Instant,
    raw: Vec<i16>,
    epoch: u32,
}

/// Cuts each speaker's decoded Discord voice (48 kHz stereo s16) into sentences.
pub struct Capture {
    t0: Instant,
    open: HashMap<u64, Open>,
}

impl Capture {
    pub fn new(t0: Instant) -> Self {
        Self { t0, open: HashMap::new() }
    }

    /// `pcm`: one 20 ms packet as songbird decodes it.
    pub fn voice(&mut self, user: u64, epoch: u32, pcm: &[i16], now: Instant) -> Option<Utterance> {
        let o = self.open.entry(user).or_insert_with(|| Open { start: now, last: now, raw: Vec::new(), epoch });
        o.last = now;
        o.raw.extend_from_slice(pcm);
        // A long monologue is cut here, not on silence.
        (now.duration_since(o.start) >= MAX_SENTENCE).then(|| self.close(user)).flatten()
    }

    /// Call every ~100 ms: closes the sentences followed by `SILENCE`.
    pub fn tick(&mut self, now: Instant) -> Vec<Utterance> {
        let done: Vec<u64> = self.open.iter().filter(|(_, o)| now.duration_since(o.last) >= SILENCE).map(|(u, _)| *u).collect();
        done.into_iter().filter_map(|u| self.close(u)).collect()
    }

    /// End of the meeting: everything still open.
    pub fn flush(&mut self) -> Vec<Utterance> {
        let users: Vec<u64> = self.open.keys().copied().collect();
        users.into_iter().filter_map(|u| self.close(u)).collect()
    }

    /// Opt-out: the sentence in progress is thrown away.
    pub fn forget(&mut self, user: u64) {
        self.open.remove(&user);
    }

    fn close(&mut self, user: u64) -> Option<Utterance> {
        let o = self.open.remove(&user)?;
        Some(Utterance { user, start: o.start.duration_since(self.t0).as_secs_f64(), pcm16k: bobby_infer::listen::to_16k(&o.raw), epoch: o.epoch })
    }
}

// ---------- transcript ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub user: String,
    pub name: String,
    /// Seconds from the start of the meeting.
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub lang: String,
    /// Whisper time for this sentence.
    pub stt_ms: u32,
    /// From the end of the sentence to its text being ready (how far behind live the transcript runs).
    pub lag_ms: u32,
}

pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// `[00:12:34] Alex : text`, the language noted when it is not French.
pub fn line_md(l: &Line) -> String {
    let lang = if l.lang.is_empty() || l.lang == "fr" { String::new() } else { format!(" _({})_", l.lang) };
    format!("[{}] **{}** : {}{lang}", clock(l.start), l.name, l.text)
}

pub fn transcript_md(title: &str, lines: &[Line], absent: &[String]) -> String {
    let mut out = format!("# Transcription — {title}\n\n");
    let mut names: Vec<&str> = lines.iter().map(|l| l.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    out += &format!("Participants enregistrés : {}\n\n", if names.is_empty() { "aucun".into() } else { names.join(", ") });
    for a in absent {
        out += &format!("_{a} a choisi de ne pas être enregistré._\n\n");
    }
    for l in lines {
        out += &line_md(l);
        out += "\n\n";
    }
    out
}

// ---------- summary ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Action {
    pub qui: String,
    pub quoi: String,
    #[serde(default)]
    pub quand: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub resume: String,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default)]
    pub actions: Vec<Action>,
    #[serde(default)]
    pub questions: Vec<String>,
}

fn summary_schema() -> serde_json::Value {
    let list = serde_json::json!({"type": "array", "items": {"type": "string"}});
    serde_json::json!({
        "type": "object",
        "properties": {
            "resume": {"type": "string"},
            "decisions": list,
            "actions": {"type": "array", "items": {"type": "object", "properties": {
                "qui": {"type": "string"}, "quoi": {"type": "string"}, "quand": {"type": "string"}
            }, "required": ["qui", "quoi", "quand"]}},
            "questions": list,
        },
        "required": ["resume", "decisions", "actions", "questions"],
    })
}

const SYSTEM: &str = "Tu rédiges le compte rendu d'une réunion à partir de sa transcription automatique (elle peut contenir des fautes de reconnaissance). \
N'invente rien : seulement ce qui a été dit. Écris en français, phrases courtes. \
resume : 3 à 5 phrases sur l'essentiel. decisions : ce qui a été décidé. \
actions : chaque tâche confiée, qui la fait (prénom tel qu'il apparaît) et pour quand si c'est dit, sinon \"\". \
questions : ce qui reste ouvert ou sans réponse. Une liste peut être vide. \
Au plus 8 éléments par liste, les plus importants, chacun en une phrase de moins de 20 mots.";

/// Transcript lines grouped into chunks of at most `max` characters (a line is never split).
pub fn chunks(lines: &[String], max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in lines {
        match out.last_mut() {
            Some(c) if c.len() + l.len() < max => {
                c.push('\n');
                c.push_str(l);
            }
            _ => out.push(l.clone()),
        }
    }
    out
}

async fn ask(llm: &impl Understand, user: String) -> Result<Summary, String> {
    let v = llm.chat(&[ChatMsg::new("system", SYSTEM), ChatMsg::new("user", &user)], &summary_schema(), 2000).await.map_err(|e| e.to_string())?;
    serde_json::from_value(v).map_err(|e| format!("summary JSON: {e}"))
}

/// One call per chunk, then one call merging the partial summaries (map-reduce) when there are several.
pub async fn summarize(llm: &impl Understand, lines: &[Line]) -> Result<Summary, String> {
    let plain: Vec<String> = lines.iter().map(|l| format!("[{}] {} : {}", clock(l.start), l.name, l.text)).collect();
    if plain.is_empty() {
        return Ok(Summary { resume: "Rien n'a été dit (ou rien n'a pu être transcrit).".into(), ..Default::default() });
    }
    let parts = chunks(&plain, CHUNK_CHARS);
    let n = parts.len();
    let mut partial = Vec::new();
    for (i, p) in parts.into_iter().enumerate() {
        let head = if n > 1 { format!("Partie {} sur {n} de la réunion.\n\n", i + 1) } else { String::new() };
        let q = format!("{head}Transcription :\n{p}");
        // One retry: a cut or malformed answer is rare and rarely happens twice.
        let s = match ask(llm, q.clone()).await {
            Ok(s) => s,
            Err(_) => ask(llm, q).await?,
        };
        partial.push(s);
    }
    if partial.len() == 1 {
        return Ok(partial.remove(0));
    }
    let json = serde_json::to_string(&partial).unwrap_or_default();
    match ask(llm, format!("Voici les comptes rendus des {n} parties d'une même réunion, dans l'ordre. Fusionne-les en un seul, sans doublons :\n{json}")).await {
        Ok(s) => Ok(s),
        Err(e) => {
            eprintln!("[meeting] merging the {n} partial summaries failed ({e}): keeping them side by side");
            Ok(concat(partial))
        }
    }
}

/// The partial summaries one after the other, when the model cannot merge them.
pub fn concat(parts: Vec<Summary>) -> Summary {
    let mut out = Summary::default();
    let n = parts.len();
    for (i, p) in parts.into_iter().enumerate() {
        out.resume += &format!("{}Partie {} sur {n} : {}", if i > 0 { "\n\n" } else { "" }, i + 1, p.resume.trim());
        out.decisions.extend(p.decisions);
        out.actions.extend(p.actions);
        out.questions.extend(p.questions);
    }
    out
}

/// Writes `summary.md` in `dir` from the transcript; returns the summary, its Markdown and the time it took.
pub async fn write_summary(dir: &Path, title: &str, lines: &[Line], duration: f64, llm: &impl Understand, engine: &str) -> (Result<Summary, String>, String, u128) {
    let t = Instant::now();
    let summary = summarize(llm, lines).await;
    let ms = t.elapsed().as_millis();
    let mut participants: Vec<String> = lines.iter().map(|l| l.name.clone()).collect();
    participants.sort();
    participants.dedup();
    let md = match &summary {
        Ok(s) => summary_md(title, s, &participants, duration, engine),
        Err(e) => format!("# Compte rendu — {title}\n\nLe résumé a échoué ({e}). La transcription complète est dans transcript.md.\n"),
    };
    let _ = std::fs::write(dir.join("summary.md"), &md);
    (summary, md, ms)
}

pub fn summary_md(title: &str, s: &Summary, participants: &[String], duration: f64, engine: &str) -> String {
    let list = |v: &[String]| if v.is_empty() { "- (aucune)\n".to_string() } else { v.iter().map(|x| format!("- {x}\n")).collect() };
    let mut out = format!("# Compte rendu — {title}\n\n");
    out += &format!("Durée : {} · Participants : {}\n\n", clock(duration), participants.join(", "));
    out += &format!("## En bref\n\n{}\n\n## Décisions\n\n{}\n## Actions\n\n", s.resume.trim(), list(&s.decisions));
    if s.actions.is_empty() {
        out += "- (aucune)\n";
    } else {
        out += "| Qui | Quoi | Quand |\n|---|---|---|\n";
        for a in &s.actions {
            let cell = |x: &str| x.replace('|', "/").replace('\n', " ");
            out += &format!("| {} | {} | {} |\n", cell(&a.qui), cell(&a.quoi), cell(&a.quand));
        }
    }
    out += &format!("\n## Questions ouvertes\n\n{}\n", list(&s.questions));
    out += &format!("---\n_Résumé automatique par Bobby ({engine}), à vérifier avec la transcription._\n");
    out
}

// ---------- the meeting ----------

#[derive(Default)]
struct People {
    names: HashMap<u64, String>,
    /// Opt-out generation per speaker: bumped on each opt-out, so a sentence queued before it is dropped.
    epoch: HashMap<u64, u32>,
    out: HashSet<u64>,
    /// Told about the recording (voice announcement, or present at the start).
    pub announced: HashSet<u64>,
}

pub struct Meeting {
    pub dir: PathBuf,
    pub title: String,
    pub t0: Instant,
    /// Who started it (gets the summary) and in which voice channel.
    pub starter: u64,
    pub channel: u64,
    capture: Mutex<Capture>,
    people: Mutex<People>,
    lines: Arc<Mutex<Vec<Line>>>,
    tx: Mutex<Option<UnboundedSender<Utterance>>>,
    worker: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

/// What `finish` produced, with the timings for the logs and the replay report.
#[derive(Debug)]
pub struct Report {
    pub dir: PathBuf,
    pub lines: usize,
    pub duration: f64,
    /// From the end of the meeting to the last sentence transcribed.
    pub drain_ms: u128,
    pub summary_ms: u128,
    pub summary: Result<Summary, String>,
    pub summary_md: String,
}

impl Meeting {
    /// Creates `<root>/_meetings/<date>_<time>/` and starts the Whisper worker (one sentence at a time, in the order they end).
    pub fn start<T: Transcribe + Send + Sync + 'static>(root: &Path, starter: u64, channel: u64, stt: Arc<T>, hotwords: String) -> std::io::Result<Arc<Self>> {
        let base = root.join("_meetings");
        purge_old(&base, KEEP_DAYS);
        let now = chrono::Local::now();
        let title = now.format("%d/%m/%Y %Hh%M").to_string();
        let mut dir = base.join(now.format("%Y-%m-%d_%Hh%M").to_string());
        let mut n = 2;
        while dir.exists() {
            dir = base.join(format!("{}_{n}", now.format("%Y-%m-%d_%Hh%M")));
            n += 1;
        }
        std::fs::create_dir_all(dir.join("audio"))?;
        let (tx, mut rx) = unbounded_channel::<Utterance>();
        let t0 = Instant::now();
        let m = Arc::new(Meeting {
            dir: dir.clone(),
            title,
            t0,
            starter,
            channel,
            capture: Mutex::new(Capture::new(t0)),
            people: Default::default(),
            lines: Default::default(),
            tx: Mutex::new(Some(tx)),
            worker: Mutex::new(None),
        });
        let weak = Arc::downgrade(&m);
        let worker = tokio::spawn(async move {
            while let Some(u) = rx.recv().await {
                let Some(m) = weak.upgrade() else { break };
                m.transcribe(&*stt, &hotwords, u).await;
            }
        });
        *m.worker.lock().unwrap() = Some(worker);
        // Closes silent sentences; ends by itself once the meeting is finished (sender gone).
        let weak = Arc::downgrade(&m);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let Some(m) = weak.upgrade() else { break };
                if m.tx.lock().unwrap().is_none() {
                    break;
                }
                let done = m.capture.lock().unwrap().tick(Instant::now());
                done.into_iter().for_each(|u| m.queue(u));
            }
        });
        Ok(m)
    }

    pub fn set_name(&self, user: u64, name: &str) {
        self.people.lock().unwrap().names.entry(user).or_insert_with(|| name.to_string());
    }

    pub fn knows(&self, user: u64) -> bool {
        self.people.lock().unwrap().names.contains_key(&user)
    }

    /// True the first time for a user: the caller then tells them about the recording.
    pub fn announce(&self, user: u64) -> bool {
        self.people.lock().unwrap().announced.insert(user)
    }

    pub fn opted_out(&self, user: u64) -> bool {
        self.people.lock().unwrap().out.contains(&user)
    }

    /// One 20 ms packet of a speaker (48 kHz stereo). Dropped at once for someone who opted out.
    pub fn voice(&self, user: u64, pcm: &[i16], now: Instant) {
        let epoch = {
            let p = self.people.lock().unwrap();
            if p.out.contains(&user) {
                return;
            }
            p.epoch.get(&user).copied().unwrap_or(0)
        };
        let done = self.capture.lock().unwrap().voice(user, epoch, pcm, now);
        if let Some(u) = done {
            self.queue(u);
        }
    }

    fn queue(&self, u: Utterance) {
        if let Some(tx) = &*self.tx.lock().unwrap() {
            let _ = tx.send(u);
        }
    }

    /// Stops recording `user` and deletes everything of theirs in this meeting (lines, audio, open sentence).
    pub fn opt_out(&self, user: u64) {
        {
            let mut p = self.people.lock().unwrap();
            p.out.insert(user);
            *p.epoch.entry(user).or_default() += 1;
        }
        self.capture.lock().unwrap().forget(user);
        let id = user.to_string();
        self.lines.lock().unwrap().retain(|l| l.user != id);
        self.rewrite_jsonl();
        if let Ok(rd) = std::fs::read_dir(self.dir.join("audio")) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().ends_with(&format!("_{id}.wav")) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }

    pub fn opt_in(&self, user: u64) {
        self.people.lock().unwrap().out.remove(&user);
    }

    fn still_wanted(&self, u: &Utterance) -> bool {
        let p = self.people.lock().unwrap();
        !p.out.contains(&u.user) && p.epoch.get(&u.user).copied().unwrap_or(0) == u.epoch
    }

    /// The audio goes to disk first (a crash mid-meeting loses nothing), then Whisper, then one JSON line appended.
    async fn transcribe<T: Transcribe>(&self, stt: &T, hotwords: &str, u: Utterance) {
        if !self.still_wanted(&u) {
            return;
        }
        let end = u.start + u.pcm16k.len() as f64 / 16_000.0;
        let wav = self.dir.join("audio").join(format!("{:08}_{}.wav", (u.start * 1000.0) as u64, u.user));
        write_wav(&wav, &u.pcm16k);
        let res = stt.transcribe(&u.pcm16k, hotwords).await;
        let lag_ms = (self.t0.elapsed().as_secs_f64() - end).max(0.0) * 1000.0;
        // An opt-out may have arrived while Whisper ran.
        if !self.still_wanted(&u) {
            let _ = std::fs::remove_file(&wav);
            return;
        }
        if res.is_ok() {
            let _ = std::fs::remove_file(&wav);
        }
        match res {
            Ok(t) if !t.text.trim().is_empty() => {
                let name = self.people.lock().unwrap().names.get(&u.user).cloned().unwrap_or_else(|| u.user.to_string());
                let line = Line { user: u.user.to_string(), name, start: u.start, end, text: t.text.trim().to_string(), lang: t.lang, stt_ms: t.ms, lag_ms: lag_ms as u32 };
                eprintln!("[meeting] {}", line_md(&line));
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(self.dir.join("transcript.jsonl")) {
                    let _ = writeln!(f, "{}", serde_json::to_string(&line).unwrap_or_default());
                }
                self.lines.lock().unwrap().push(line);
            }
            Ok(_) => {}
            // The audio stays in audio/ so the sentence is not lost.
            Err(e) => eprintln!("[meeting] whisper failed, audio kept in {}: {e}", wav.display()),
        }
    }

    fn rewrite_jsonl(&self) {
        let body: String = self.lines.lock().unwrap().iter().map(|l| serde_json::to_string(l).unwrap_or_default() + "\n").collect();
        let _ = std::fs::write(self.dir.join("transcript.jsonl"), body);
    }

    /// Ends the meeting: the last sentences are transcribed, then transcript.md/json and summary.md are written and
    /// `engine` names the summary model in summary.md.
    pub async fn finish(&self, llm: &impl Understand, engine: &str) -> Report {
        let duration = self.t0.elapsed().as_secs_f64();
        let ended = Instant::now();
        let rest = self.capture.lock().unwrap().flush();
        rest.into_iter().for_each(|u| self.queue(u));
        self.tx.lock().unwrap().take();
        let worker = self.worker.lock().unwrap().take();
        if let Some(w) = worker {
            let _ = w.await;
        }
        let drain_ms = ended.elapsed().as_millis();
        let mut lines = self.lines.lock().unwrap().clone();
        lines.sort_by(|a, b| a.start.total_cmp(&b.start));
        let absent: Vec<String> = {
            let p = self.people.lock().unwrap();
            p.out.iter().map(|u| p.names.get(u).cloned().unwrap_or_else(|| u.to_string())).collect()
        };
        let _ = std::fs::write(self.dir.join("transcript.json"), serde_json::to_string_pretty(&lines).unwrap_or_default());
        let _ = std::fs::write(self.dir.join("transcript.md"), transcript_md(&self.title, &lines, &absent));
        let _ = std::fs::remove_file(self.dir.join("transcript.jsonl"));
        // Transcribed audio is already gone (see `transcribe`): only sentences Whisper failed on remain.
        let _ = std::fs::remove_dir(self.dir.join("audio")); // only when empty
        let (summary, md, summary_ms) = write_summary(&self.dir, &self.title, &lines, duration, llm, engine).await;
        Report { dir: self.dir.clone(), lines: lines.len(), duration, drain_ms, summary_ms, summary, summary_md: md }
    }
}

fn write_wav(path: &Path, pcm16k: &[f32]) {
    let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    if let Ok(mut w) = hound::WavWriter::create(path, spec) {
        for &s in pcm16k {
            let _ = w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16);
        }
        let _ = w.finalize();
    }
}

/// Deletes meeting folders not modified for `days` days.
pub fn purge_old(base: &Path, days: u64) {
    let Ok(rd) = std::fs::read_dir(base) else { return };
    let limit = Duration::from_secs(days * 86_400);
    for e in rd.flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > limit);
        if old && e.path().is_dir() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

// ---------- voice commands (after "Bobby, ...") ----------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    Start,
    Stop,
    OptOut,
    OptIn,
}

fn plain(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            '’' | '-' => if c == '-' { ' ' } else { '\'' },
            c => c,
        })
        .collect()
}

/// "Bobby, lance le compte rendu" / "arrête l'enregistrement" / "ne m'enregistre pas" / "tu peux m'enregistrer".
pub fn voice_command(text: &str) -> Option<Command> {
    let t = plain(text);
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if has(&["ne m'enregistre pas", "m'enregistre plus", "ne m'enregistres pas", "sans moi", "pas m'enregistrer"]) {
        return Some(Command::OptOut);
    }
    if has(&["peux m'enregistrer", "enregistre moi", "avec moi"]) {
        return Some(Command::OptIn);
    }
    if !has(&["compte rendu", "compte-rendu", "enregistrement", "transcription", "reunion"]) {
        return None;
    }
    if has(&["arrete", "stop", "termine", "fin ", "finis", "coupe"]) {
        Some(Command::Stop)
    } else if has(&["lance", "commence", "demarre", "enregistre", "start", "fais le", "fais un"]) {
        Some(Command::Start)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bobby_proto::infer::{InferError, Transcript};

    fn packet(v: i16) -> Vec<i16> {
        vec![v; 1920] // 20 ms of 48 kHz stereo
    }

    #[test]
    fn capture_cuts_per_speaker_on_silence() {
        let t0 = Instant::now();
        let mut c = Capture::new(t0);
        let ms = |n| t0 + Duration::from_millis(n);
        assert!(c.voice(1, 0, &packet(1000), ms(1000)).is_none());
        assert!(c.voice(2, 0, &packet(1000), ms(1500)).is_none());
        assert!(c.voice(1, 0, &packet(1000), ms(1020)).is_none());
        assert!(c.tick(ms(1800)).is_empty()); // 780 ms of silence for 1: still open
        let done = c.tick(ms(1950));
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].user, 1);
        assert!((done[0].start - 1.0).abs() < 1e-6);
        assert_eq!(done[0].pcm16k.len(), 2 * 320); // two 20 ms packets at 16 kHz mono
        assert_eq!(c.flush().len(), 1); // speaker 2 still open
    }

    #[test]
    fn capture_cuts_long_monologue_and_forgets() {
        let t0 = Instant::now();
        let mut c = Capture::new(t0);
        assert!(c.voice(1, 0, &packet(5), t0).is_none());
        let u = c.voice(1, 0, &packet(5), t0 + MAX_SENTENCE).expect("cut at MAX_SENTENCE");
        assert_eq!(u.user, 1);
        c.voice(2, 0, &packet(5), t0);
        c.forget(2);
        assert!(c.flush().is_empty());
    }

    #[test]
    fn voice_commands() {
        assert_eq!(voice_command("Bobby, lance le compte rendu"), Some(Command::Start));
        assert_eq!(voice_command("Bobby démarre l'enregistrement de la réunion"), Some(Command::Start));
        assert_eq!(voice_command("Bobby, arrête le compte-rendu."), Some(Command::Stop));
        assert_eq!(voice_command("Bobby termine la réunion"), Some(Command::Stop));
        assert_eq!(voice_command("Bobby, ne m'enregistre pas"), Some(Command::OptOut));
        assert_eq!(voice_command("Bobby tu peux m'enregistrer"), Some(Command::OptIn));
        assert_eq!(voice_command("Bobby mets de la musique"), None);
        assert_eq!(voice_command("Bobby, c'est quoi la réunion de demain ?"), None);
    }

    #[test]
    fn markdown_and_chunks() {
        let l = Line { user: "1".into(), name: "Alice".into(), start: 3725.4, end: 3727.0, text: "On valide.".into(), lang: "fr".into(), stt_ms: 700, lag_ms: 900 };
        assert_eq!(line_md(&l), "[01:02:05] **Alice** : On valide.");
        let en = Line { lang: "en".into(), ..l.clone() };
        assert!(line_md(&en).ends_with("_(en)_"));
        let md = transcript_md("t", &[l], &["Bob".into()]);
        assert!(md.contains("Participants enregistrés : Alice") && md.contains("Bob a choisi de ne pas être enregistré"));
        let c = chunks(&["aaaa".into(), "bbbb".into(), "cccc".into()], 10);
        assert_eq!(c, vec!["aaaa\nbbbb".to_string(), "cccc".to_string()]);
    }

    #[test]
    fn summary_markdown() {
        let s = Summary {
            resume: "On lance la v2.".into(),
            decisions: vec!["Sortie le 15".into()],
            actions: vec![Action { qui: "Marc".into(), quoi: "Tests | perf".into(), quand: "vendredi".into() }],
            questions: vec![],
        };
        let md = summary_md("t", &s, &["Marc".into()], 65.0, "Qwen3-4B");
        assert!(md.contains("| Marc | Tests / perf | vendredi |"));
        assert!(md.contains("## Questions ouvertes\n\n- (aucune)"));
        assert!(md.contains("00:01:05"));
    }

    struct FakeStt;
    impl Transcribe for FakeStt {
        async fn transcribe(&self, pcm16k: &[f32], _: &str) -> Result<Transcript, InferError> {
            Ok(Transcript { text: format!("{} échantillons", pcm16k.len()), lang: "fr".into(), ms: 1 })
        }
    }

    struct FakeLlm(Mutex<usize>);
    impl Understand for FakeLlm {
        async fn chat(&self, m: &[ChatMsg], _: &serde_json::Value, _: u32) -> Result<serde_json::Value, InferError> {
            *self.0.lock().unwrap() += 1;
            assert!(m[1].content.contains("échantillons") || m[1].content.contains("Fusionne"));
            Ok(serde_json::json!({"resume": "ok", "decisions": ["d"], "actions": [{"qui": "A", "quoi": "x", "quand": ""}], "questions": []}))
        }
    }

    #[tokio::test]
    async fn meeting_end_to_end_with_opt_out() {
        let root = std::env::temp_dir().join(format!("bobby-meeting-{}", std::process::id()));
        let m = Meeting::start(&root, 1, 9, Arc::new(FakeStt), "Bobby".into()).unwrap();
        m.set_name(1, "Alice");
        m.set_name(2, "Bob");
        let t = Instant::now();
        m.voice(1, &packet(100), t);
        m.voice(2, &packet(100), t);
        tokio::time::sleep(Duration::from_millis(1300)).await; // ticker closes both
        m.opt_out(2);
        m.voice(2, &packet(100), Instant::now()); // ignored
        let llm = FakeLlm(Mutex::new(0));
        let r = m.finish(&llm, "fake").await;
        assert_eq!(r.lines, 1);
        let md = std::fs::read_to_string(r.dir.join("transcript.md")).unwrap();
        assert!(md.contains("**Alice** : 320 échantillons"), "{md}");
        assert!(!md.contains("**Bob**") && md.contains("Bob a choisi de ne pas être enregistré"));
        assert!(!r.dir.join("audio").exists(), "transcribed audio is deleted");
        assert!(std::fs::read_to_string(r.dir.join("summary.md")).unwrap().contains("| A | x |  |"));
        assert_eq!(*llm.0.lock().unwrap(), 1);
        let c = concat(vec![Summary { resume: "a".into(), decisions: vec!["d1".into()], ..Default::default() }, Summary { resume: "b".into(), decisions: vec!["d2".into()], ..Default::default() }]);
        assert_eq!(c.resume, "Partie 1 sur 2 : a\n\nPartie 2 sur 2 : b");
        assert_eq!(c.decisions, ["d1", "d2"]);
        let _ = std::fs::remove_dir_all(root);
    }
}

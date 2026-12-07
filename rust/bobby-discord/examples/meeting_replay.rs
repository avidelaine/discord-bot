//! End-to-end check of meeting transcripts with nobody recorded: a scripted 3-person meeting is spoken by the local
//! Piper voices, turned into Discord's packets (48 kHz stereo, 20 ms, one stream per speaker, silence not sent),
//! replayed in real time into `meeting::Meeting`, transcribed by the real Whisper and summarised by llama-server.
//!
//! cargo run --release -p bobby-discord --features local-stt,local-tts --example meeting_replay -- <models dir> <output root> [script.txt]
//!
//! A script line is `name|voice|lang|gap seconds|text` (voice: bobby or claude; a negative gap overlaps the previous
//! speaker). Writes `<output root>/_meetings/<date>/` plus `replay-input.wav` and `replay-report.md` there.

use bobby_discord::meeting::{clock, Meeting};
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SCRIPT: &str = "\
Alice|bobby|fr|0|Bon, on commence. Le but aujourd'hui, c'est de décider la date de sortie de la version deux et de répartir les tâches.
Marc|claude|fr|0.8|De mon côté, le nouveau module de paiement est presque fini. Il me reste les tests de charge.
Alice|bobby|fr|0.7|Tu peux les terminer pour quand ?
Marc|claude|fr|0.6|Je pense vendredi prochain, si le serveur de test est disponible.
Sam|claude|en|0.9|Sorry, quick one in English. The test server is booked until Wednesday, so Friday works for me.
Alice|bobby|fr|0.8|Parfait. Alors on décide de sortir la version deux le quinze janvier.
Marc|claude|fr|-0.4|D'accord pour le quinze janvier.
Sam|claude|en|0.7|Agreed. I will update the documentation and the release notes before the twelfth.
Alice|bobby|fr|0.9|Merci Sam. Il reste une question ouverte : est-ce qu'on garde l'ancienne interface pour les clients existants ?
Marc|claude|fr|0.8|Je ne sais pas, il faudrait demander à l'équipe commerciale.
Alice|bobby|fr|0.7|D'accord, je leur pose la question cette semaine. Marc, tu t'occupes aussi de la migration de la base de données ?
Marc|claude|fr|0.6|Oui, je la prépare pour le dix janvier.
Alice|bobby|fr|0.8|Très bien. Récapitulons : sortie le quinze janvier, tests de charge vendredi, documentation avant le douze. Merci à tous.
";

struct Turn {
    user: u64,
    start: f64,
    pcm48: Vec<i16>, // stereo interleaved
}

/// Piper's 22 050 Hz mono -> Discord's 48 kHz stereo (linear interpolation: good enough for synthetic speech).
fn to_discord(rate: u32, mono: &[i16]) -> Vec<i16> {
    let n = (mono.len() as f64 * 48_000.0 / f64::from(rate)) as usize;
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        let x = i as f64 * f64::from(rate) / 48_000.0;
        let (j, f) = (x as usize, x.fract());
        let a = f64::from(mono[j.min(mono.len() - 1)]);
        let b = f64::from(mono[(j + 1).min(mono.len() - 1)]);
        let v = (a + (b - a) * f) as i16;
        out.extend([v, v]);
    }
    out
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let models = PathBuf::from(args.get(1).expect("models dir"));
    let root = PathBuf::from(args.get(2).expect("output root"));
    let script = args.get(3).map(|p| std::fs::read_to_string(p).expect("script")).unwrap_or_else(|| SCRIPT.to_string());

    let t = Instant::now();
    let tts = bobby_infer::tts::LocalTts::new(&models.join("piper"), &models.join("espeak-ng-data")).expect("piper");
    let mut ids = std::collections::HashMap::new();
    let mut turns = Vec::new();
    let mut cursor = 1.0;
    for line in script.lines().filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = line.splitn(5, '|').collect();
        let (name, voice, lang, gap, text) = (f[0], f[1], f[2], f[3].parse::<f64>().unwrap_or(0.7), f[4]);
        let next_id = 1000 + ids.len() as u64;
        let user = *ids.entry(name.to_string()).or_insert(next_id);
        let wav = tts.wav(text, lang, voice).expect("synthesis");
        let r = hound::WavReader::new(Cursor::new(wav)).expect("wav");
        let rate = r.spec().sample_rate;
        let mono: Vec<i16> = r.into_samples::<i16>().map_while(Result::ok).collect();
        let pcm48 = to_discord(rate, &mono);
        let start = (cursor + gap).max(0.0);
        cursor = start + pcm48.len() as f64 / 2.0 / 48_000.0;
        turns.push(Turn { user, start, pcm48 });
    }
    let length = cursor + 1.0;
    println!("[replay] {} turns, {} speakers, {:.1} s of meeting, synthesised in {} ms", turns.len(), ids.len(), length, t.elapsed().as_millis());

    let t = Instant::now();
    let stt = Arc::new(bobby_infer::SttSlot::loaded(bobby_infer::Stt::from_addr("local", &models).expect("whisper")));
    println!("[replay] Whisper loaded in {} ms", t.elapsed().as_millis());
    let mut names: Vec<&str> = ids.keys().map(String::as_str).collect();
    names.sort_unstable();
    let hot = format!("{}, Bobby", names.join(", "));
    let m = Meeting::start(&root, 1000, 1, stt, hot).expect("meeting dir");
    for (n, u) in &ids {
        m.set_name(*u, n);
    }

    // What the meeting sounded like, for a human check (16 kHz mono mix).
    let mut mix = vec![0f32; (length * 16_000.0) as usize + 1];
    for tr in &turns {
        let s = (tr.start * 16_000.0) as usize;
        for (k, v) in bobby_infer::listen::to_16k(&tr.pcm48).into_iter().enumerate() {
            if let Some(x) = mix.get_mut(s + k) {
                *x = (*x + v).clamp(-1.0, 1.0);
            }
        }
    }
    let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(m.dir.join("replay-input.wav"), spec).expect("wav");
    mix.iter().for_each(|v| w.write_sample((v * 32767.0) as i16).unwrap());
    w.finalize().unwrap();

    // Real-time replay: one 20 ms packet per speaking user per tick, like songbird's VoiceTick.
    let frames = (length / 0.02) as usize;
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    for k in 0..frames {
        tick.tick().await;
        let now = Instant::now();
        let at = k as f64 * 0.02;
        for tr in &turns {
            let off = ((at - tr.start) * 48_000.0).round() as i64 * 2;
            if off >= 0 && (off as usize) + 1920 <= tr.pcm48.len() {
                m.voice(tr.user, &tr.pcm48[off as usize..off as usize + 1920], now);
            }
        }
    }

    let llm_url = std::env::var("LLM_URL").unwrap_or_else(|_| "http://127.0.0.1:8080".into());
    let llm = bobby_infer::HttpLlm::with_timeout(&llm_url, Duration::from_secs(120));
    let r = m.finish(&llm, "Qwen3-4B, local").await;
    let lines: Vec<bobby_discord::meeting::Line> = serde_json::from_str(&std::fs::read_to_string(r.dir.join("transcript.json")).unwrap()).unwrap();

    let mut rep = format!("# Replay report\n\n{} turns spoken by {} synthetic speakers, {:.1} s replayed in real time.\n\n", turns.len(), ids.len(), r.duration);
    rep += "| Start | Speaker | Audio (s) | Whisper (ms) | Ready after end of sentence (ms) |\n|---|---|---|---|---|\n";
    for l in &lines {
        rep += &format!("| {} | {} | {:.1} | {} | {} |\n", clock(l.start), l.name, l.end - l.start, l.stt_ms, l.lag_ms);
    }
    let n = lines.len().max(1) as f64;
    let stt_avg = lines.iter().map(|l| f64::from(l.stt_ms)).sum::<f64>() / n;
    let lag_max = lines.iter().map(|l| l.lag_ms).max().unwrap_or(0);
    let audio: f64 = lines.iter().map(|l| l.end - l.start).sum();
    let stt_total: f64 = lines.iter().map(|l| f64::from(l.stt_ms)).sum::<f64>() / 1000.0;
    rep += &format!("\n- Sentences transcribed: {} of {} turns\n- Whisper: {:.0} ms per sentence on average, {:.1} s of GPU work for {:.1} s of speech ({:.0}% of real time)\n- Longest wait for a line after its sentence ended: {} ms\n- After the meeting: last sentences {} ms, summary {} ms ({})\n",
        r.lines, turns.len(), stt_avg, stt_total, audio, 100.0 * stt_total / audio.max(0.1), lag_max, r.drain_ms, r.summary_ms, if r.summary.is_ok() { "ok" } else { "failed" });
    std::fs::write(r.dir.join("replay-report.md"), &rep).unwrap();
    println!("{rep}\n{}\n[replay] files in {}", r.summary_md, r.dir.display());
}

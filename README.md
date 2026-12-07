# Bobby, assistant vocal Discord

Say "Bobby, move Zyklon to Gaming" (or "Bobby, déplace Zyklon dans Gaming") in a voice channel: Bobby says "Ça marche." and does it, like a coworker, in the language you spoke. French and English both work. Everything runs locally on Windows and costs nothing.

```
Discord voice ──► bot/ (Node, discord.js, @discordjs/voice 0.19 with DAVE)
                    │  one PCM stream per speaker, streamed over a WebSocket while the person speaks
                    ▼
                  voice/ (Python) ── wake word model on the CPU, fed live: "Bobby" heard mid-sentence lights
                    │                Bobby's green ring (near-silent audio); no "Bobby", the sentence stops here
                    │  end of the sentence (600 ms of silence)
                    ▼
                  Whisper large-v3-turbo on the GPU, French/English auto-detected, server names as hotwords
                    │  text
                    ▼
                  bot/brain.js ── "Bobby" found? ── llama-server (Qwen3-4B-Instruct, JSON constrained: a short
                    │                                analysis first, then the actions), with the last 10 exchanges
                    │  names matched against the real server roster, guardrails
                    ▼
                  Discord action done silently; Bobby speaks only to answer, explain an "I can't" or report an error
```

## Install (once)

Requirements: Windows, an NVIDIA GPU, Node 22+, Python 3.11, ffmpeg on the PATH.

- `_bin/yt-dlp.exe`: the Windows binary from the yt-dlp GitHub releases (for YouTube music).

- `_bin/llama/`: llama.cpp Windows CUDA 12.4 build (`llama-bXXXX-bin-win-cuda-12.4-x64.zip` + `cudart-…zip`, from the llama.cpp GitHub releases).
- `models/Qwen3-4B-Instruct-2507-Q4_K_M.gguf`: from `unsloth/Qwen3-4B-Instruct-2507-GGUF` on Hugging Face.
- `models/piper/fr_FR-siwis-medium.onnx`, `models/piper/en_US-lessac-medium.onnx` (Bobby's voices), `models/piper/fr_FR-tom-medium.onnx`, `models/piper/en_US-ryan-medium.onnx` (Claude's voices) and their `.onnx.json`: from `rhasspy/piper-voices`.
- Python: `py -3.11 -m venv voice/.venv`, then `voice/.venv/Scripts/pip install faster-whisper fastapi "uvicorn[standard]" scipy piper-tts openwakeword==0.6.0 nvidia-cublas-cu12 "nvidia-cudnn-cu12==9.*" sounddevice`, then `voice/.venv/Scripts/python -c "from openwakeword.utils import download_models; download_models(['hey_jarvis'])"` (fetches openWakeWord's shared feature models).
- `models/wakeword/bobby.onnx` and `bobby.onnx.data`: the custom "Bobby" wake word model (see below). Without it, every sentence goes through Whisper.
- PC control: `voice/.venv/Scripts/pip install -r voice/requirements-pc.txt` (Windows media sessions and volume).
- Node: `cd bot && npm install`.

Whisper downloads itself into `models/whisper_models` on first start.

## Configure

`.env` at the root:

| Variable | Role |
|---|---|
| `DISCORD_TOKEN`, `GUILD_ID` | Bot token and server ID |
| `SUPER_ADMINS` | Discord IDs with every right, including PC control and managing rights by voice. |
| `ADMINS` | Discord IDs of admins (moderation, Bobby's messages, Claude questions). Super admins are admins too. |
| `PRIME_ROLE` | Discord role (name or ID) whose members get music, the to-do lists and questions about Bobby (default `Team Prime`). |
| `RECORD_SILENCE_MS` | Silence that ends a sentence (default 600). Lower is faster but cuts you off if you pause. |
| `CLAUDE_MODEL` | Claude model for those questions (default `haiku`). |
| `TEXT_CHANNEL` | Text channel (name or ID) where Bobby posts lists and answers asked in writing (it never echoes what it says). Empty: the channel where `/join` was typed. |
| `WAKE_THRESHOLD` | Wake word score needed to wake Whisper (default 0.10). Higher means fewer wasted transcriptions but more missed "Bobby". |
| `WAKE_SOUND` | `beep` brings back the 880 Hz beep. Default: Bobby says "Oui" (`voice/oui.wav`, his Piper voice recorded once) the moment he hears his name, on Discord and on the PC. |

The bot needs the **Connect**, **Speak**, **Mute Members**, **Deafen Members**, **Move Members**, **Send Messages** and **Read Message History** permissions (the last one to find its own messages to edit or delete). It deliberately does not have **Manage Messages**: it can only delete its own messages. No privileged intent is required.

## Run

- `start.cmd` opens the three parts (LLM, voice, bot) in three minimized windows. Each part restarts by itself 3 s after a crash.
- `node start.js`: the same in one console, one colored line per event, also written to `_logs/bobby.log`.
- `start-headless.cmd`: the same with no window at all (logs in `_logs/`), for gaming.
- `stop.cmd` stops whichever of these is running.

In Discord, join a voice channel and type `/join`. Bobby then follows the group: a move that includes the speaker ("déplace-nous dans PRIME", "mets-moi dans Général", "tout le monde dans Working") takes Bobby along, music included, and "viens dans PRIME" / "rejoins-nous" / "come here" bring it alone (Prime). If everyone leaves its channel, Bobby joins whoever typed `/join`; if that person is not in voice, the music pauses and Bobby leaves after 2 minutes unless someone comes back. Logs: `_logs/bot.log`, `_logs/voice.log`, `_logs/llm.log`, and the journal of every exchange `_logs/conversations.jsonl`.

Each command prints its timings: `[temps] stt … · llm … · action … · total …`.

## Local mode (Bobby on the PC)

While Bobby is not in a Discord voice channel, it listens to the PC microphone and answers on the PC speakers (`voice/local.py`): same wake word, same Whisper, same brain, for the super admin only (it is their PC). "Bobby, connecte-toi sur Discord" joins the voice channel they are in, and the PC stops listening; "Bobby, repasse en local" (or `/leave`) leaves Discord and the PC listens again. Music needs Discord (Bobby says so); everything else works the same. `LOCAL_MODE=off` in `.env` turns it off. The mic is ignored while Bobby speaks, so it never hears itself.

## Control app

### Desktop app (Rust, `rust/bobby-app`)

One program replaces `Bobby.cmd`, the Node server, the PowerShell sampler and `nvidia-smi`: a Tauri 2 app with an icon in the notification area. Build it with `cargo build --release` in `rust/`, then run `rust/target/release/bobby-app.exe` (stop the Node app first with `stop.cmd`: both want port 4100).

- **Tray icon:** green = Bobby running, amber = started elsewhere (`start.cmd`, `node start.js`), grey = stopped. Left click opens the window; the menu has Ouvrir, Démarrer, Arrêter, Redémarrer, Lancer au démarrage de Windows (a per-user registry entry that starts the app hidden) and Quitter.
- **Window:** the same UI as below, served by the app on http://127.0.0.1:4100 (also usable from a browser). Closing the window destroys the webview, so the app goes back to about 57 MB, and leaves Bobby running. A second launch only brings the window back.
- **Quitter stops Bobby too**, since nothing would restart or monitor the parts once the app is gone. When the app starts, it starts Bobby unless Bobby already runs elsewhere (`start_bobby_on_launch`).
- **Supervisor:** the same rules as `app/supervisor.js`: a part that exits is restarted after 3 s, Stop kills each part's whole process tree, `_logs/bobby.pid` keeps a single Bobby at a time, part output goes to `_logs/bobby.log`, and a running `llama-server.exe` that the app did not start means "started elsewhere" (Start is refused, Stop runs `stop.cmd keep-app`).
- **Metrics:** by direct system calls (`sysinfo` for CPU, RAM and the parts with their child processes, NVML from the NVIDIA driver for GPU, VRAM and temperature): no PowerShell, no `nvidia-smi`. Same sampling as before (2 s live, one row per 10 s kept for 30 days) in the same `_logs/metrics.db`, so the history carries over.
- **Settings:** one file, `%APPDATA%\Bobby\bobby.toml` (or the path in `BOBBY_CONFIG`), written with today's values on first run: `port`, `root` (Bobby's folder, found from the exe location), `start_bobby_on_launch`, and each part's `cmd`, `args`, `cwd` and `keep` (log filter).
- **In-process speech:** `stt = "local"` / `tts = "local"` under `[models]` run Whisper and Piper inside the app instead of calling the voice service (models are read from `[data] models`). Build with `cargo build --release --features local-stt,local-tts`; `local-stt` needs the CUDA toolkit and CMake, with `CUDA_PATH` written with forward slashes (CMake rejects `C:Program Files...`), and a short `CARGO_TARGET_DIR` from a worktree (Windows path limit). The Rust Discord client does the same with `VOICE_URL=local` (and an optional `MODELS_DIR`), built with the same features on `bobby-discord`. Setting a URL back is the rollback; if a local engine fails to load, the app logs it and falls back to `http://127.0.0.1:3000`.
- **All-Rust Bobby:** `brain = "rust"` and `discord = "rust"` under `[run]` (both, or neither) run the brain (`bobby-core`) and the Discord client (`bobby-discord`) inside the app, started and stopped with Bobby: the supervisor no longer starts the `bot` part, nor `voice` when `stt` and `tts` are both `"local"` (Whisper is then loaded once, shared by Discord and the PC microphone). One brain hears both: Discord caps (moderation, text, music) go to the Discord client, PC caps (media, volume, apps, power) run in the app, and Bobby's voice goes to Discord while he is in a voice call, else to the PC speakers (local mode, the super admin only, `LOCAL_MODE=off` in `.env` turns it off). `/join`, `/leave`, `/surnoms` keep the same rights. The Discord client restarts 3 s after a gateway failure. Rollback: either switch back to `"node"` (and the speech addresses back to a URL if the voice service is needed), then restart the app.

`cargo test` in `rust/` covers the journal read from the end, log tails, metrics bucketing, settings parsing, the origin check and the supervisor (restart and stop with dummy parts).

### Node app (kept until the desktop app is validated)

Double-click `Bobby.cmd`: it starts the control server (`app/server.js`, http://127.0.0.1:4100, hidden) if needed and opens it in its own Edge window. Closing the window leaves Bobby running; `stop.cmd` stops Bobby and the server.

- **Header:** Bobby's state and Start / Restart / Stop (it also stops a Bobby started with `start.cmd`).
- **Tableau de bord:** each part (LLM, voice, bot) up or down, live CPU, RAM, GPU, VRAM and GPU temperature, CPU and RAM per part, and today's counters: sentences captured, addressed to Bobby, executed, failed, median latency.
- **Journal:** every captured sentence against what was executed, live, filtered by category, person, text and day; a row shows what the LLM understood and the time of each step.
- **Ressources:** 30 days of history (SQLite in `_logs/metrics.db`, a row every 10 s), from 15 min to 30 days, with min / average / max, and Bobby's own RAM. VRAM is GPU-wide: Windows does not give it per process.
- **Journaux techniques:** the raw logs of each part, live.

No dependency: Node's built-in `node:sqlite`, `nvidia-smi` and one PowerShell sampler for the per-part numbers. `node start.js` (one console) uses the same supervisor (`app/supervisor.js`).

## GPU memory

Measured on an RTX 4060 (8 GB): the LLM takes 3.2 GB (context cache stored in 8 bits, `-ctk q8_0 -ctv q8_0`: 0.6 GB less, same test scores and speed) and Whisper 1.2 GB, so about 4.4 GB in all. A game that fills the rest pushes both into shared memory and answers go from under a second to minutes; Bobby then says its brain is too slow after 20 s instead of hanging. On the CPU alone (Ryzen 9 7900X) the LLM answers in 3.9 s instead of 0.6 s and Whisper turbo in 3.6 s instead of 0.2 s.

## Rights

Each action needs a role (printed at startup as `[rights] role needed per action`):

| Role | Who | Can |
|---|---|---|
| super | `SUPER_ADMINS` | everything below, PC control, nicknames, rights by voice, every to-do item |
| admin | super admins + `ADMINS` | mute, deafen, move, disconnect, messages (and Bobby's own), Claude questions |
| prime | members with the `PRIME_ROLE` Discord role | music, the time, calling Bobby to a channel, questions about Bobby and who has which rights, the to-do lists (add to the general list and their own, manage their own items) |
| others | everyone else | nothing: Bobby says "Je n'ai pas le droit de te répondre" (at most once per 30 s per person) |

The super admin changes rights by voice, stored in `data/permissions.json`: "enlève les permissions de X" (X falls to "others", whatever their Discord role), "redonne les permissions à X", "passe X admin", "retire l'admin à X". "Annule" undoes it. "Quels sont les droits de X ?" answers from the live state. Nobody can make or remove a super admin by voice, the super admin included: that only changes by editing `SUPER_ADMINS` in `.env` by hand. Asking for rights ("donne-moi tous les droits") never grants any; asked to note it, Bobby adds it to the list, signed by whoever asked.

## What Bobby understands

- **Moderation:** mute and unmute ("dé-mute" too), deafen and undeafen, move, drag someone to your channel ("drague X"), disconnect, post a message in a text channel. "Moi", "ici", "tout le monde", "sauf X" and several requests in one sentence all work.
- **Bobby's own messages (admin):** "modifie ton dernier message en …", "supprime ton dernier message", "nettoie dev-bot-test" (deletes every message Bobby wrote there, after a "oui"). Never other people's messages.
- **Music (Prime):** endless by default: "joue du hardstyle" or "joue Bohemian Rhapsody" keeps going with similar songs from the YouTube Mix of the last track (any artist; the next song is found while the current one plays), "mets que du Adèle Castillon" plays only that artist, "joue juste Blinding Lights" plays that song alone; "mets une radio jazz" (the word radio) picks a web radio from Radio Browser; pause, resume, skip, stop, replay, "ajoute X à la file", the queue, volume up/down/to N, "c'est quoi ce son". Music ducks while Bobby speaks, crossfades between tracks (2 s) and fades out on skip and stop (1 s). "Stop" alone stops the music if any and otherwise does nothing; Bobby only leaves on "pars", "quitte le salon", "tu peux partir".
- **PC (super admin):** media on the PC ("mets pause sur le PC", "musique suivante sur Spotify", through Windows media sessions, no simulated keys), Windows volume ("monte le son du PC"), launch games (Steam, Valorant through the Riot Client, Epic) and apps from the Start menu ("ouvre Claude"), close them ("ferme Apex Legends": the open window whose title or process matches), GPU info, lock / sleep / shut down after a spoken "oui". Only launching an app takes the focus.
- **Nicknames (super admin):** "appelle Zyklon le Grec", then "vire le Grec"; "renomme le surnom X en Y", "supprime le surnom X", "qui a quel surnom ?" (table posted in the text channel, only when "surnom" is said), and the `/surnoms` slash command. Stored in `data/aliases.json`.
- **To-do lists (Prime):** one shared general list and one personal list per person, in `data/todo.json`; each item keeps its author, date, list and done flag. "Retiens …", "note …", "pour la prochaine fois …", "il faudrait que tu …", "rajoute dans la liste …" add the full sentence, untruncated. "Montre ce que tu as retenu" / "la liste d'Ilias" / "ma liste" post the full list (author and date) in the text channel and say the count and the first 3 items; "le point 2 est fait", "supprime le dernier point", "mets le dernier point dans ma liste". Filters: "qu'est-ce qui a déjà été fait ?", "ce qui reste à faire", "les points ajoutés par Marie" (numbers stay the list's own). Bobby never says it noted something unless an item was really saved: otherwise it asks "Tu veux que je l'ajoute à la liste ?" and a "oui" adds it.
- **About Bobby (Prime):** questions about Bobby, its voice, wake word, who has which rights, the people on the server or the conversation are answered locally from facts rebuilt at each question (capabilities declared by the action modules, roles, `.env`, `data/permissions.json`, nicknames, lists), never sent to Claude. "Quelle heure est-il", "qu'est-ce que tu sais faire".
- **Interrupting Bobby:** while Bobby speaks, the person it is answering can say "stop", "arrête", "chut", "tais-toi", "c'est bon", "ok merci" (or "shut up", "that's enough", "ok thanks") without "Bobby": the voice stops at once, the music keeps playing ("Bobby, stop la musique" for that). An admin can stop it too, with "Bobby, stop"; anyone else's stop is ignored. Interruptions are written to the journal.
- **Answers in writing:** "dis-moi par écrit ce que tu sais faire", "écris-moi la liste", "envoie-moi les surnoms", "in writing": Bobby posts the full answer in `TEXT_CHANNEL` and only says "Je t'envoie ça dans dev-bot-test". It works for capabilities, to-do lists, rights ("qui a quels droits", "les droits de Lucas"), nicknames and Claude's answers (longer, with markdown, when asked in writing). "Écris-le dans général" posts the last answer in another channel (admin outside `TEXT_CHANNEL`). "Dans le chat", "montre-moi" and "affiche" ask for writing too, with the channel anywhere in the sentence ("explique dans le chat dev-bot-test ce que tu sais faire" posts the capabilities card).
- **Posts:** capabilities (one field per role), to-do lists (one field per item, with a done mark, author and date), rights and nicknames are Discord embeds with consistent colors; nicknames are an aligned monospace table. Everything is split to Discord's limits (2000 characters per message, 25 fields and 6000 characters per embed). Spoken replies are never echoed in text.
- **Conversation context:** the last 10 exchanges of the voice channel (everyone who talked to Bobby, within 30 minutes: what was said, what Bobby did, what it answered) go to the LLM, to the "about" answers and to Claude, so "ça", "le dernier", "pareil pour Marie", "non pas lui, Zyklon", "réessaie" or "refais" (the speaker's own last request) make sense. It is rebuilt from the journal at startup: a restart loses nothing.
- **Thinking before acting:** the LLM first writes a short analysis (order, capability question, correction or chat; feasible or not, and why; sure or not), then the actions. A capability question is answered, never run ("es-tu capable de couper le micro de Lucas ?" → "Oui, je peux… Tu veux que je le fasse ?", and a "oui" does it; read-only answers like the time or the capabilities are just given). Something impossible gets a real "I can't" with the reason instead of the nearest action ("supprime mes messages": Bobby only deletes its own; "volume à 200 %": "le maximum c'est 100 %, je le mets à fond"). A correction redoes the previous request ("j'aurais voulu des tableaux" posts it in writing). "Appelle-moi sur Discord": bots cannot call, Bobby offers a mention instead.
- **Coworker tone:** an order gets a short ack ("D'accord.", "Ça marche.", "Je m'en occupe.", "C'est parti.", "Entendu.", never twice in a row), synthesized once at startup and played as soon as the transcript shows an order; the action is then done silently. A question gets its answer with no ack. "Bobby ?" alone gets "Oui ?", and the next sentence is the order without "Bobby" (8 s). Otherwise "Bobby" is always required: Bobby never answers a sentence that was not addressed to it. Bobby speaks again only for an answer, an error or something useful (which track, which list item). A distinct low two-tone sound means "heard Bobby, but did not understand" or "you have no rights". Spoken replies end with 0.4 s of silence so Discord does not cut the last syllable.
- **Meeting transcripts (Rust client, anyone in the voice channel):** `/reunion action:debut` or "Bobby, lance le compte rendu" joins your voice channel and records each speaker apart; every sentence is transcribed by Whisper while the meeting runs, behind Bobby's own commands. "Bobby, arrête le compte rendu", `/reunion action:fin`, or Bobby leaving voice ends it: `_meetings/<date>/transcript.md` + `transcript.json` (who, when, what, language) and `summary.md` (in short, decisions, actions with owner and date, open questions, written by the local Qwen3-4B: nothing leaves the PC), and the summary is sent by DM to whoever started it. Consent: Bobby says and posts that it records, the voice channel status shows "🔴 Compte rendu en cours", anyone joining later is told, and "Bobby, ne m'enregistre pas" or `/reunion action:sans-moi` stops recording that person and deletes what they already said (`avec-moi` to come back). Audio is deleted as soon as it is transcribed (kept only if Whisper failed); meetings older than 90 days are deleted. Bobby needs the "Set Voice Channel Status" permission for the status. Check without recording anyone: `cargo run --release -p bobby-discord --features local-stt,local-tts --example meeting_replay -- <models> <output root>`.
- **Mentions (admin):** "arrobase-moi dans dev-bot-test pour me rappeler de lancer Apex", "ping Lucas sur annonces": users only, never @everyone / @here. A text channel's name never resolves to a voice channel for a move.
- **Claude as a second brain (admins):** when the local model says it is unsure (an ambiguous or complex request), Bobby says "Je réfléchis." and Claude Haiku reads the same prompt and picks among the same actions (5-10 s); the same guards and rights apply.
- **Undo and cancel:** "annule" undoes the last action (moderation, nicknames, to-do list, rights); a sentence that ends in "annule" or "laisse tomber" is dropped entirely.
- **Claude:** genuine world-knowledge questions ("c'est quoi la capitale de l'Australie ?": culture, news, science, maths, explanations) are forwarded to Claude Haiku through the Claude Code CLI, for admins, and the answer is spoken with a different voice (Piper tom / ryan). Everything else stays local: a question about Bobby, the server, the people present or the conversation, a note request, feedback or an opinion about Bobby never goes to Claude. Claude runs in an empty folder with every tool disabled except web search, no MCP servers and no user settings. Bobby checks `claude auth status` at startup; while Claude Code is not logged in, it answers "Claude n'est pas encore branché" at once.

Polite wrappers ("est-ce que tu peux …", "s'il te plaît", "can you … please") are ignored by the LLM-free shortcuts. Disconnecting someone, acting on three people or more, cleaning a channel, and lock / sleep / shutdown wait for a "oui": any sentence that starts with a yes and contains neither "non" nor "pas" ("oui je confirme Bobby je confirme"), with rights checked again at that moment. If a name is ambiguous, Bobby asks which one you meant. If the LLM is down, Bobby says "Mon cerveau ne répond pas".

## Code layout

`bot/brain.js` is the core (shortcuts, LLM with its analysis step, guards on the LLM's choice, names, rights, confirm, offers, undo, the shared conversation, the coworker-tone report, the "never a fake noted" rule). `voice/server.py` serves `/listen` (WebSocket: live wake word, gate, then Whisper), `/transcribe` (the same in one POST) and `/tts`. Each feature is a module in `bot/actions/` that brings its action types, prompt lines, examples, shortcuts, required role, `run` and spoken reply (contract at the top of `brain.js`): adding a feature means adding a file. `bot/format.js` builds the embeds and tables and splits them to Discord's limits. `bot/music/` is the player (PCM mixer with ducking, radios, yt-dlp). `voice/pc.py` serves Windows media and volume to the bot.

## The wake word model

"Bobby" is detected by a tiny [openWakeWord](https://github.com/dscripka/openWakeWord) model (about 400 KB, roughly 0.1 s of CPU per sentence). It was trained in WSL2 on the GPU from:

- 30,000 synthetic "Bobby" spoken by the 900 English voices of Piper LibriTTS,
- 2,100 French-accented "Bobby" generated with three French Piper voices,
- 20 real recordings of the owner's voice, each duplicated 100 times with different noise and room echo,
- the standard openWakeWord negative set (2,000 hours of speech, noise and music).

On held-out real recordings, at the default threshold of 0.10, it lets through 9 of 10 "Bobby" and stops 14 of 15 look-alike sentences (0.08 was tried after near-misses at 0.06-0.12 in real use: it let a second look-alike through, so it was not kept) ("hobby", "lobby", "bébé"...) before Whisper. The threshold is deliberately low: a false trigger only costs one transcription, because the bot still requires "Bobby" in the transcript before acting. A model trained on English voices only detected none of the real recordings, so real recordings matter.

The model is kept out of git because it was trained partly on a personal voice.

### Self-training

The voice service keeps real sentences in `_training/collected/` (gitignored): every one that passed the wake word gate, with its transcript, and every near-miss scoring 0.003 or more (`COLLECT_MIN_SCORE`), about 150 a day. To improve the model on the owner's real way of calling Bobby (often "Bobby, <request>" in one breath):

1. `voice/.venv/Scripts/python _training/label_collected.py` (GPU free): Whisper, not the wake word model, transcribes the near-misses; those holding "Bobby" are the misses, the best positives; the others are real hard negatives.
2. `wsl -d Ubuntu -- bash "/mnt/c/.../_training/retrain.sh"`: retrains with them (~35 min on the GPU).
3. `voice/.venv/Scripts/python _training/bench.py models/wakeword/bobby.onnx _training/models/latest/bobby.onnx`: compares the models on held-out synthetic "Bobby, <request>" sentences, the owner's recordings and the collected clips; copy the new one to `models/wakeword/` only if it does better.

Since the misses are labeled by Whisper, the model also learns from what it failed to hear, so the owner never has to slow down to be heard. Once it is reliable, the collection threshold and the wake threshold can go back up.

## Tests

- `node bot/wake.test.js`: detection of "Bobby" in the transcript, including the spellings Whisper produces ("Bobbie", "Dibobby"...).
- `node bot/unit.test.js`: shortcuts, names, rights, cancel, undo, nicknames, music and PC commands (dry run: nothing is launched, closed, locked or shut down), to-do lists and their rights, note requests, the "never a fake noted" rule, long confirmations, guards on the LLM's choice, the untouchable super admin, rights answers that follow "passe X admin" and blacklists, history, Bobby following the group, interruptions (only the person answered, admins with "Bobby"), answers in writing and Discord's limits, and every miss of the 2026-11-12/13 tests (conversation rebuilt from the journal, capability questions, "I can't" guards, mentions, text vs voice channels, written mode, list filters, acks and silent actions through `hear`), without the LLM.
- `node bot/music/music.test.js`: the mixer's ducking and fades, and a radio and a YouTube track streamed to a sink without Discord (needs the network).
- `node bot/intent.test.js` (llama-server running): comprehension score on French and English sentences, a routing set (sentences that must stay local, including every wrong Claude routing seen in the journal, and some that must go to Claude), sentences with history, a batch 4 set (capability questions, "I can't", corrections, "pareil pour…", mentions) checked on what Bobby would do (run, offer or answer), how often the model is unsure (each one would cost a Claude call), and LLM latency. Add every sentence Bobby gets wrong in real use.

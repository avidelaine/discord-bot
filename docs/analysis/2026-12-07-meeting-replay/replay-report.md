# Replay report

13 turns spoken by 3 synthetic speakers, 71.5 s replayed in real time.

| Start | Speaker | Audio (s) | Whisper (ms) | Ready after end of sentence (ms) |
|---|---|---|---|---|
| 00:00:01 | Alice | 7.2 | 746 | 1686 |
| 00:00:09 | Marc | 6.2 | 654 | 1645 |
| 00:00:15 | Alice | 1.5 | 508 | 1436 |
| 00:00:18 | Marc | 4.3 | 635 | 1525 |
| 00:00:23 | Sam | 4.9 | 696 | 1677 |
| 00:00:29 | Alice | 4.3 | 733 | 1719 |
| 00:00:32 | Marc | 2.0 | 468 | 1389 |
| 00:00:35 | Sam | 3.6 | 770 | 1740 |
| 00:00:40 | Alice | 6.2 | 653 | 1612 |
| 00:00:47 | Marc | 3.7 | 698 | 1687 |
| 00:00:51 | Alice | 5.9 | 767 | 1680 |
| 00:00:58 | Marc | 3.1 | 591 | 1544 |
| 00:01:02 | Alice | 8.4 | 691 | 1625 |

- Sentences transcribed: 13 of 13 turns
- Whisper: 662 ms per sentence on average, 8.6 s of GPU work for 61.3 s of speech (14% of real time)
- Longest wait for a line after its sentence ended: 1740 ms
- After the meeting: last sentences 650 ms, summary 4736 ms (ok)

## Resources (sampled every ~2 s during the run, RTX 4060 8 GB)

| Process | Peak RAM | Peak GPU memory | CPU time |
|---|---|---|---|
| meeting_replay (Whisper large-v3-turbo int8 + Piper for the synthetic voices) | 2 463 MB | 1 317 MB | 45.7 s over the run |
| llama-server (Qwen3-4B, summary) | 2 864 MB | 3 187 MB | 4.7 s |

GPU memory, whole card: 4 612 MB to 6 021 MB at peak. Meeting mode adds no model: in the app Whisper and Qwen3-4B are already loaded, and the summary uses llama-server's usual 8 192-token context. The ~1.6 s from the end of a sentence to its line is 0.9 s of silence detection plus ~0.7 s of Whisper.

# Trial results

One row per trial of the [new-user protocol](protocol.md). Use `not recorded`
for any value that was not written down. Never estimate or fill in a value
afterwards. The exit gate in [#210](https://github.com/eemaldi/genaimage/issues/210)
passes for a trial with at least 1 of 4 images recognisable in under 10
minutes and an overall score of at least 7.

Scores: overall is 0 to 10. The five items are 1 to 5 (see the survey in
the protocol).

| Date | Participant | Build commit | Hardware | Models | Time to recognisable image | Images recognisable out of 4 | Overall (0-10) | Clarity | Trust | Speed | Image quality | Would use again | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 2026-12-04 | not recorded (new user, baseline) | not recorded (image built 2026-11-27, before epic 10) | AMD Radeon RX 9070 XT, ROCm (host details not recorded) | Text `qwen3:8b`; vision none selected; checkpoint `sd_xl_base_1.0.safetensors` | not recorded (no recognisable image) | 0 (no recognisable image; no batch of four) | 3 | not recorded | not recorded | not recorded | not recorded | not recorded | Baseline report: [2026-12-04-new-user-qa.md](2026-12-04-new-user-qa.md). Chat produced no run; Generate page gave weak SDXL results. |

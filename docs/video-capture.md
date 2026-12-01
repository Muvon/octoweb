# Recording a tab over MCP

A screenshot shows the page after an action. It cannot show a transition that jumped, a splash screen that flashed, or an animation that stalled. Use video when the intermediate frames are the evidence; keep using screenshots for static state.

1. Call `browser_start_video` with `{"tab_id":7,"fps":15}`. The reply includes the resolved tab ID and means the **first frame has been encoded**, not just that a timer has been armed.
2. Drive the page normally. For example, click a button and wait for its completion message. The user can keep working in another tab.
3. Call `browser_stop_video` with that same tab ID. It returns `path`, `mime_type`, `bytes`, `width`, `height`, `frames` and `duration_ms`. The path is **on the Mac running Octoweb**, not necessarily on the MCP client. Copy the MP4 if you need to keep it; otherwise remove it and its private temporary directory. No media bytes go into the model context.

## Capture and privacy limits

- Captures one workspace-scoped WKWebView viewport, not the desktop, cursor, browser chrome, microphone or system audio. WebKit controls which pixels it makes available to snapshots; don't use this for protected video or as a display-compositor profiler.
- One active recording per browser. Target 1–30 fps (default 15), up to 15 seconds, longest edge at most 1280 pixels. Request a lower rate for slow transitions. Capture is wall-clock, not a deterministic animation clock or a guarantee of every display frame.
- After the time limit, stop still collects the finished clip for two minutes. Closing the tab discards its uncollected clip. Pausing agents cancels an active recording and blocks collection until agents resume.
- Compressed segments stay in memory until collection, capped at 8 MiB per clip. Only a successful collection hands off a file in a new user-private directory. Like a screenshot, it may include account or form data.

## Why this path

[Playwright's screencast API](https://playwright.dev/docs/api/class-screencast) also supports start/stop on an open page. Its [video recorder](https://github.com/microsoft/playwright/blob/main/packages/playwright-core/src/server/videoRecorder.ts) feeds frames to a separate FFmpeg process. Octoweb instead sends WebKit snapshots to an in-process AVFoundation H.264 writer, requesting hardware acceleration when available. There is no intermediate PNG/JPEG encode, clipboard write, per-frame MCP transfer, or external encoder to install. At most one snapshot/encode is outstanding; late frames are skipped and timestamps preserve the elapsed time.

[Hameed et al., CACM (2011)](https://doi.org/10.1145/2001269.2001291) measured the energy cost of general-purpose versus specialized H.264 encoding. [Farhat et al., GMSys (2024)](https://doi.org/10.1145/3652104.3652526) studied coding energy across ARM and x86 platforms. That evidence motivates using the platform encoder; neither paper benchmarked this browser, and neither proves an energy saving on a particular Mac.

## Measured comparison

Apple M5, macOS 26.7.2, release Octoweb vs Playwright WebKit 1.66.0-alpha-2026-11-18 (revision 2395). Five fresh pages per recorder, same local fixture, 1280 × 732 output, target 15 fps. Each recording started on red, ran the one-second CSS transition in `tests/fixtures/video.html`, and stopped on `animationend`. Stop latency was measured at each client's API boundary, including Octoweb's localhost MCP round trip.

| Median | Octoweb | Playwright screencast |
|---|---:|---:|
| Stop call → finalized local file | 5.57 ms | 55.92 ms |
| Artifact size | 7,203 bytes | 105,829 bytes |
| Decoded frames | 16 | 29 |
| Media duration (ffprobe) | 1.067 s | 1.934 s |

This is a short, flat-color transition, **not** a general compression or energy benchmark. The codecs (H.264 vs VP9), WebKit builds, and output tails differ. Both ran the same action; the file-size ratio is not a comparison at equal media duration or equal visual quality. Octoweb's `duration_ms` is wall-clock capture time; the last encoded sample can extend playback slightly.

To reproduce: serve `tests/fixtures` over localhost. In each fresh `video.html` tab, await recording start, add the `playing` class to `document.body`, await its `animationend`, then time only the awaited stop. Use `browser_start_video` / `browser_stop_video` in Octoweb and `page.screencast.start({path, size: {width: 1280, height: 732}, fps: 15})` / `page.screencast.stop()` in Playwright. Count frames with `ffprobe -count_frames`, not the requested frame rate.

The live regression tests exercise background animation playback, tab isolation, duplicate calls, close and automatic cutoff:

```sh
python3 test_mcp.py --filter video_
```

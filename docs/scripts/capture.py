"""Record Valley's production frontend. All pages, input samples and media stay local."""

import argparse
import subprocess
import tempfile
from pathlib import Path
from urllib.parse import unquote, urlsplit

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[2]
VIEW = {"width": 1152, "height": 672}
VIDEO = {"width": 1440, "height": 840}
FPS = 30
SAMPLE = "请把 type script 的示例和 mark down 文档发到 git hub。"


def ffmpeg(*args):
    return ["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", *map(str, args)]


def make_signal(path):
    # Synthetic test tone with a varying envelope. Never use a system microphone.
    src = r"aevalsrc=0.6*sin(2*PI*220*t)*pow(0.5+0.5*sin(5*t+0.28*sin(19*t))\,3)*(0.66+0.34*sin(23*t)):s=48000:d=8"
    subprocess.run(ffmpeg("-f", "lavfi", "-i", src, "-c:a", "pcm_s16le", path), check=True)


def local_assets(route, dist):
    url = urlsplit(route.request.url)
    path = (dist / unquote(url.path).lstrip("/")).resolve()
    if url.hostname == "valley.test" and path.is_relative_to(dist) and path.is_file():
        route.fulfill(path=path)
    else:
        route.abort()


def record(page, out):
    frames = []
    wait = page.wait_for_timeout

    def radio(label, ms=660):
        page.get_by_role("radio", name=label, exact=True).click()
        wait(ms)

    def turn(expected, direction="下一张"):
        page.get_by_role("button", name=direction, exact=True).click()
        page.get_by_role("option", name=expected, selected=True, exact=True).wait_for()
        wait(220)

    def shot(name):
        page.mouse.move(10, 10)
        page.screenshot(path=out / (name + ".png"), caret="hide")

    def seconds():
        return (frames[-1]["timestamp"] - frames[0]["timestamp"]) / 1000

    page.goto("https://valley.test/index.html")
    page.get_by_role("option", name="模式", selected=True).wait_for()
    wait(900)
    turn("快捷键")
    shot("hotkeys")
    page.screencast.start(size=VIDEO, quality=96, on_frame=lambda f: frames.append(f))
    wait(300)
    turn("麦克风")
    page.locator(".meter-bar.lit").nth(43).wait_for(timeout=5000)
    shot("microphone")
    wait(460)
    radio("深色", 1000)
    turn("快捷键", "上一张")
    radio("按住说话", 420)
    radio("按一下开始，再按结束", 360)
    turn("模式", "上一张")
    radio("自然整理")
    shot("local")
    radio("跟随系统")
    turn("快捷键")
    loop_end = seconds()

    radio("词典")
    turn("试一句", "上一张")
    field = page.get_by_placeholder("写一句识别出来的原话")
    field.fill("请把 ")
    field.press_sequentially("type script", delay=65)
    field.fill("请把 type script 的示例和 mark down 文档发到 ")
    field.press_sequentially("git hub", delay=65)
    field.fill(SAMPLE)
    page.get_by_role("heading", name="试一句", exact=True).click()
    for word in ["GitHub", "TypeScript", "Markdown"]:
        page.locator("mark", has_text=word).first.wait_for()
    wait(800)
    radio("深色")
    shot("dictionary")
    wait(680)

    radio("设置", 900)
    preview = page.get_by_role("radio", name="录音", exact=True)
    preview.wait_for()
    crop = page.locator('[aria-label="录音胶囊"]').first.bounding_box()
    assert crop, "Missing built-in recording preview"
    center = (crop["x"] + crop["width"] / 2, crop["y"] + crop["height"] / 2)
    clip_start = seconds()
    wait(1670)
    radio("处理中", 1190)
    radio("录音", 910)
    page.screencast.stop()
    if seconds() < 5 or len(frames) < 100:
        raise RuntimeError("Not enough frames for a useful demo.")
    print(f"Recorded {len(frames)} frames, {seconds():.2f}s. Loop: {loop_end:.2f}s.")
    return frames, loop_end, clip_start, center


def desktop_stills(ctx, out):
    # Isolated stills only. Simulate a fresh install with engines but no weights.
    # The video itself always runs in the normal browser preview without this shim.
    settings = ctx.new_page()
    settings.add_init_script("""
        window.__TAURI_INTERNALS__ = {
          transformCallback() { return 1; },
          async invoke(cmd) {
            if (cmd === 'get_config') return {mode: 'faithful'};
            if (cmd === 'get_polish_status') return {state: 'off', detail: ''};
            if (cmd === 'plugin:event|listen') return 1;
            if (cmd === 'get_decisions') return {accept: {}, canonical: {}, sound_alike: false};
            if (cmd === 'model_status') return {
              weight: 'missing', path: 'runtime/', target: 'models/', managed: false,
              blocked: false, missingEngine: [],
              job: {active: false, cancelling: false, received: 0, source: null, error: null}
            };
            throw new Error('Unexpected command: ' + cmd);
          }
        };
    """)
    settings.goto("https://valley.test/index.html#settings")
    settings.get_by_text("待下载", exact=True).nth(1).wait_for()
    settings.get_by_role("button", name="从魔搭下载 Qwen3.5-4B").wait_for()
    settings.wait_for_timeout(840)
    settings.screenshot(path=out / "models.png")
    settings.get_by_role("radio", name="跟随系统", exact=True).click()
    settings.wait_for_timeout(710)
    settings.get_by_role("radio", name="听写", exact=True).click()
    settings.get_by_role("button", name="上一张", exact=True).click()
    settings.get_by_role("option", name="诊断", selected=True, exact=True).wait_for()
    settings.get_by_text("默认关闭", exact=True).wait_for()
    settings.mouse.move(10, 10)
    settings.wait_for_timeout(400)
    settings.screenshot(path=out / "comparison.png")
    settings.close()


def encode(out, frames, loop_end, clip_start, center):
    # Resample by the frame timestamps; preserve holds when the app isn't painting.
    movie = out / "valley.mp4"
    cmd = ffmpeg("-f", "image2pipe", "-framerate", FPS, "-c:v", "mjpeg", "-i", "-",
                 "-an", "-map_metadata", "-1", "-c:v", "libx264", "-threads", 4,
                 "-pix_fmt", "yuv420p", "-crf", 16, "-movflags", "+faststart", movie)
    index = 0
    origin = frames[0]["timestamp"]
    with subprocess.Popen(cmd, stdin=subprocess.PIPE) as pipe:
        for a, b in zip(frames, frames[1:]):
            while origin + index * 1000 / FPS < b["timestamp"]:
                pipe.stdin.write(a["data"])
                index += 1
        pipe.stdin.write(frames[-1]["data"])
    if pipe.returncode:
        raise RuntimeError("MP4 encoding failed.")

    def gif(name, filters, *opts):
        graph = (filters + ",split[base][colors];"
                 "[colors]palettegen=stats_mode=diff:reserve_transparent=0[pal];"
                 "[base][pal]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle")
        subprocess.run(ffmpeg(*opts, "-i", movie, "-filter_complex", graph,
                              "-loop", 0, out / name), check=True)

    gif("valley.gif", "fps=18,scale=864:-1:flags=lanczos", "-t", loop_end)
    x, y = center
    crop = f"crop=340:84:{round(x - 170)}:{round(y - 42)}"
    gif("capsule.gif", crop + ",fps=20", "-ss", clip_start)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dist", type=Path, default=ROOT / "app" / "dist")
    parser.add_argument("--out", type=Path, default=ROOT / "dist" / "docs-media")
    args = parser.parse_args()
    dist = args.dist.resolve()
    if not (dist / "index.html").is_file():
        parser.error("Run pnpm build in app/ first.")
    args.out.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory() as tmp, sync_playwright() as pw:
        wav = Path(tmp) / "tone.wav"
        make_signal(wav)
        browser = pw.chromium.launch(channel="msedge", headless=True, args=[
            "--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream",
            f"--use-file-for-fake-audio-capture={wav}", "--mute-audio", "--disable-background-networking",
        ])
        ctx = browser.new_context(viewport=VIEW, device_scale_factor=1.25, locale="zh-CN",
                                  color_scheme="light", service_workers="block", permissions=[])
        ctx.route("**/*", lambda route: local_assets(route, dist))
        errors = []
        ctx.on("page", lambda page: page.on("pageerror", lambda err: errors.append(str(err))))
        page = ctx.new_page()
        take = record(page, args.out)
        desktop_stills(ctx, args.out)
        browser.close()
        if errors:
            raise RuntimeError(errors)
    encode(args.out, *take)


if __name__ == "__main__":
    main()

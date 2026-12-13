"""Render Valley's production UI at 60 Hz. All pages, input samples and media stay local."""

import argparse
import hashlib
import math
import subprocess
import sys
from pathlib import Path
from urllib.parse import unquote, urlsplit

from playwright.sync_api import sync_playwright

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
VIEW = {"width": 1280, "height": 720}
FPS = 60
MOVIE = "Valley-Demo-4K60.mp4"
SAMPLE = "请把 type script 的示例和 mark down 文档发到 git hub。"


def ffmpeg(*args):
    return ["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", *map(str, args)]


def local_assets(route, dist):
    url = urlsplit(route.request.url)
    path = (dist / unquote(url.path).lstrip("/")).resolve()
    if url.hostname == "valley.test" and path.is_relative_to(dist) and path.is_file():
        route.fulfill(path=path)
    else:
        route.abort()


def center(locator):
    box = locator.bounding_box(timeout=3000)
    assert box, f"Missing control: {locator}"
    return box["x"] + box["width"] / 2, box["y"] + box["height"] / 2


class Scene:
    def __init__(self, ctx, out, url="index.html", start=(838, 494)):
        self.page = ctx.new_page()
        self.out = out
        self.page.goto("https://valley.test/" + url)
        self.page.wait_for_selector("#capsule-root" if url == "capsule.html" else ".topbar",
                                    state="attached")
        self.n = -60
        self.pos = start
        self.pipe = None
        self.gif = None
        self.clip = None
        self.digests = []
        self.down = False
        self.page.mouse.move(*start)
        self.hold(60)

    def frame(self, pos=None):
        if pos is not None:
            self.pos = pos
        self.page.evaluate("data => preview.step(data)",
                           [(60 + self.n) * 1000 / FPS, *self.pos, self.down])
        if self.gif and self.n % 3 == 0:
            self.gif.write(self.page.screenshot(type="png", clip=self.clip, scale="device"))
        if self.pipe:
            if self.n % 60 == 0:
                print(f"Frame {self.n}", flush=True)
            pic = self.page.screenshot(type="jpeg", quality=96, scale="device", caret="hide")
            self.pipe.write(pic)
            self.digests.append(hashlib.sha256(pic).hexdigest())
        self.n += 1

    def hold(self, count):
        for _ in range(count):
            self.frame()

    def move(self, target, count):
        x, y = self.pos
        tx, ty = target
        for i in range(1, count + 1):
            f = (1 - math.cos(math.pi * i / count)) / 2
            self.frame((x + (tx - x) * f, y + (ty - y) * f))

    def click(self, label, role="radio", travel=30, hold=36):
        self.move(center(self.page.get_by_role(role, name=label, exact=True)), travel)
        self.page.mouse.move(*self.pos)
        self.page.mouse.down()
        self.down = True
        self.hold(5)
        self.page.mouse.up()
        self.down = False
        self.hold(hold)

    def turn(self, title, forward=True, travel=30):
        self.click("下一张" if forward else "上一张", "button", travel)
        assert self.page.get_by_role("option", name=title, exact=True, selected=True).count()

    def shot(self, name):
        print(f"Frame {self.n}: {name}", flush=True)
        self.page.screenshot(path=self.out / (name + ".png"), scale="css", caret="hide")


def tour(s):
    page = s.page
    s.hold(10)
    s.turn("快捷键", travel=22)
    s.shot("hotkeys")
    s.click("按住说话", travel=19, hold=13)
    s.turn("麦克风", travel=24)
    s.move((945, 455), 16)
    assert page.locator(".meter-bar.lit").count() > 5
    s.shot("microphone")
    s.click("深色", travel=22, hold=18)
    s.click("词典", travel=21, hold=24)
    s.turn("试一句", False, travel=27)
    field = page.get_by_placeholder("写一句识别出来的原话")
    s.move(center(field), 22)
    page.mouse.click(*s.pos)
    s.move((842, 388), 15)
    for i in range(1, len(SAMPLE) + 1):
        field.fill(SAMPLE[:i], timeout=3000)
        s.hold(2 if SAMPLE[i - 1].isascii() else 4)
    for word in ("GitHub", "TypeScript", "Markdown"):
        assert page.locator("mark", has_text=word).count()
    s.hold(26)
    s.shot("dictionary")
    page.evaluate("preview.previewDesktop()")
    s.click("设置", travel=22, hold=29)
    assert page.get_by_text("待下载", exact=True).count() == 2
    s.shot("models")
    s.move((478, 409), 23)
    s.hold(16)
    s.click("处理中", travel=20, hold=35)
    s.click("录音", travel=15, hold=23)
    s.move((545, 385), 20)
    s.hold(16)
    s.shot("capsule")


def movie(ctx, out, check):
    s = Scene(ctx, out)
    if not check:
        # One image per virtual tick, already at 3840 x 2160. No scale, fps
        # conversion or extrapolation of a lower-rate screencast.
        cmd = ffmpeg("-f", "image2pipe", "-framerate", FPS, "-c:v", "mjpeg", "-i", "-",
                     "-an", "-map_metadata", "-1", "-c:v", "libx264", "-threads", 5,
                     "-preset", "veryfast", "-pix_fmt", "yuv420p", "-crf", 15,
                     "-movflags", "+faststart", out / MOVIE)
        with subprocess.Popen(cmd, stdin=subprocess.PIPE) as pipe:
            s.pipe = pipe.stdin
            tour(s)
        if pipe.returncode:
            raise RuntimeError("MP4 encoding failed.")
        (out / "frames.sha256").write_text("\n".join(s.digests) + "\n", encoding="ascii")
    else:
        tour(s)
    print(f"Tour: {s.n} frames, {s.n / FPS:.2f}s.", flush=True)
    s.page.close()


def mouse(s):
    # Use Valley's own RecordingBall, on the Settings preview backdrop.
    p = s.page
    p.add_style_tag(content="""
      #capsule-root { background: linear-gradient(155deg,#6f8f80,#a9c4b6 45%,#e9dcc2) }
    """)
    s.hold(10)
    s.move((66, 156), 17)
    for i in range(3):
        s.move((258, 146 - 5 * i), 11)
        s.move((66, 143 - 5 * i), 11)
    p.evaluate("preview.changeBall('ball')")
    s.hold(16)
    s.click("开始说话", "button", 24, 9)
    s.move((223, 163), 24)
    assert p.locator('[data-phase="listening"]').count()
    s.hold(68)
    s.click("完成录音", "button", 19, 8)
    s.move((223, 163), 20)
    assert p.locator('[data-phase="working"]').count()
    s.hold(23)
    p.evaluate("preview.changeBall('hidden')")
    s.move((238, 164), 15)


def whisper(s):
    p = s.page
    s.hold(10)
    s.move(center(p.get_by_role("button", name="开始", exact=True)), 27)
    p.mouse.move(*s.pos)
    p.mouse.down()
    s.down = True
    s.hold(5)
    p.evaluate("preview.quiet()")
    p.mouse.up()
    s.down = False
    s.move((842, 538), 26)
    assert p.get_by_text("保持安静…", exact=True).count()
    s.move((723, 547), 23)
    s.hold(85)
    assert p.get_by_text("现在轻声说一句…", exact=True).count()
    s.hold(205)
    s.move((652, 565), 24)
    s.hold(12)
    assert p.get_by_text("电平充足", exact=True).count()
    s.hold(92)


def record_gif(ctx, out, name):
    ball = name == "mouse"
    if ball:
        s = Scene(ctx, out, "capsule.html", start=(238, 164))
    else:
        s = Scene(ctx, out)
        s.turn("快捷键")
        s.turn("麦克风")
        s.move((640, 518), 15)
        card = s.page.locator(".cover-card.is-centered").bounding_box()
        s.clip = {key: card[key] + (20 if key in ("width", "height") else -10)
                  for key in ("x", "y", "width", "height")}
    # 20 fps is exactly representable in GIF's centisecond time base.
    graph = ("split[src][colors];[colors]palettegen=stats_mode=diff[pal];"
             "[src][pal]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle")
    cmd = ffmpeg("-f", "image2pipe", "-framerate", 20, "-c:v", "png", "-i", "-",
                 "-filter_complex", graph, "-loop", 0, out / (name + ".gif"))
    with subprocess.Popen(cmd, stdin=subprocess.PIPE) as pipe:
        s.gif = pipe.stdin
        (mouse if ball else whisper)(s)
    if pipe.returncode:
        raise RuntimeError(f"Encoding {name}.gif failed.")
    print(f"Rendered {name}.gif", flush=True)
    s.page.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dist", type=Path, default=ROOT / "app" / "dist")
    parser.add_argument("--out", type=Path, default=ROOT / "dist" / "docs-media")
    parser.add_argument("--check", action="store_true", help="Check the tour without encoding.")
    parser.add_argument("--chromium", help="Use this Chromium executable instead of the platform default.")
    parser.add_argument("--only", choices=["movie", "gifs"])
    args = parser.parse_args()
    dist = args.dist.resolve()
    if not (dist / "index.html").is_file():
        parser.error("Run pnpm build in app/ first.")
    args.out.mkdir(exist_ok=True, parents=True)
    with sync_playwright() as pw:
        browser = pw.chromium.launch(
            channel="msedge" if sys.platform == "win32" and not args.chromium else None,
            executable_path=args.chromium,
            headless=True, args=[
                "--use-fake-device-for-media-stream", "--mute-audio", "--disable-background-networking",
            ],
        )
        errors = []

        def scene(scale, viewport=VIEW):
            ctx = browser.new_context(viewport=viewport, device_scale_factor=scale,
                                      locale="zh-CN", color_scheme="light",
                                      service_workers="block", permissions=[])
            ctx.route("**/*", lambda route: local_assets(route, dist))
            ctx.add_init_script(path=HERE / "preview.js")
            ctx.on("page", lambda page: page.on("pageerror", lambda err: errors.append(str(err))))
            return ctx

        if args.only != "gifs":
            movie(scene(1 if args.check else 3), args.out, args.check)
        if args.only != "movie" and not args.check:
            record_gif(scene(2, {"width": 330, "height": 242}), args.out, "mouse")
            record_gif(scene(1), args.out, "quiet-voice")
        browser.close()
        if errors:
            raise RuntimeError(errors)


if __name__ == "__main__":
    main()

"""Find what is wrong in the pictures from the gallery test.

    python scripts/check_gallery.py FOLDER[=language] ... --out findings.txt
    python scripts/check_gallery.py --self-test

`ui_tests/gallery.rs` writes a .json beside each .png: every painted text (rect, clip, size, colour, cut)
and every control (role, label, rect, disabled). This reads both and lists, worst first:
  clipped        a text that is cut off and cannot be scrolled to
  text-overlap   two visible texts on top of each other
  no-label       a control that a screen reader cannot name
  control-overlap two controls that partly cover each other
  swedish        Swedish interface text in a picture of another language
  contrast       text under 4.5:1 (3:1 for icons and for text from 24 points)
  small-control  a control under 24x24 points
  small-text     text under 12 points
  small-link     a link in running text that is lower than 24 points
  shortened      text that ends in an ellipsis (fine if the whole text shows on hover)
  swedish-maybe  the same words are also in the test's own data

Known limits. Rects of texts are in points, rects of controls in pixels (accesskit). A text whose colour cannot
be found in the picture is hidden, dimmed or faded: it is counted as not measured instead of guessed at.
The language is worked out from the texts unless it is given as FOLDER=language.
"""
import argparse
from collections import Counter, defaultdict
import functools
import json
import multiprocessing
from pathlib import Path
import re
import struct
import sys
import time
import zlib

ROOT = Path(__file__).resolve().parents[1]
WORKERS = 6
WEIGHT = {
    "clipped": 10, "text-overlap": 10, "no-label": 8, "control-overlap": 7, "swedish": 6, "contrast": 5,
    "small-control": 3, "small-text": 3, "small-link": 1, "shortened": 1, "swedish-maybe": 1,
}
INTERACTIVE = set("""Button CheckBox ColorWell ComboBox DefaultButton DisclosureTriangle EditableComboBox Link ListBoxOption
    MenuItem MenuItemCheckBox MenuItemRadio MenuListOption MultilineTextInput NumberInput PasswordInput RadioButton
    SearchInput Slider SpinButton Switch Tab TextInput TreeItem UrlInput EmailInput""".split())
FIELDS = {"TextInput", "MultilineTextInput", "PasswordInput", "SearchInput", "NumberInput", "UrlInput", "EmailInput", "SpinButton"}
# egui paints this colour as "whatever the surrounding text has", so the real colour is not in the file.
PLACEHOLDER = (64, 254, 0, 128)


# ---------------- geometry: rects are (left, top, right, bottom) ----------------

def cross(a, b):
    return (max(a[0], b[0]), max(a[1], b[1]), min(a[2], b[2]), min(a[3], b[3]))


def width(r):
    return max(0.0, r[2] - r[0])


def height(r):
    return max(0.0, r[3] - r[1])


def inside(a, b, slack=1.0):
    """Is a inside b?"""
    return a[0] >= b[0] - slack and a[1] >= b[1] - slack and a[2] <= b[2] + slack and a[3] <= b[3] + slack


def center_inside(a, b):
    x, y = (a[0] + a[2]) / 2, (a[1] + a[3]) / 2
    return b[0] <= x <= b[2] and b[1] <= y <= b[3]


# ---------------- pictures ----------------

NOT_ZERO = re.compile(rb"[^\0]")


def paeth_row(f, p, w):
    """Undo the Paeth filter for one row of 4-byte pixels. Flat areas are copied, not calculated."""
    n = w * 4
    cur = bytearray(n)
    i = 0
    left = up_left = b"\0\0\0\0"
    find = NOT_ZERO.search
    while i < n:
        hit = find(f, i)
        end = (hit.start() & ~3) if hit else n
        while i < end:
            if left == up_left:
                # Nothing changes against the row above until the next stored difference.
                cur[i:end] = p[i:end]
                i = end
            elif p[i:i + 4] == up_left:
                # The row above is flat here, so this row keeps the colour to the left.
                step = 4
                while i + step * 2 <= end and p[i:i + step * 2] == up_left * (step // 2):
                    step *= 2
                cur[i:i + step] = left * (step // 4)
                i += step
            else:
                break
            left, up_left = bytes(cur[i - 4:i]), p[i - 4:i]
        if i >= n:
            break
        up = p[i:i + 4]
        for k in range(4):
            a, b, c = left[k], up[k], up_left[k]
            pa, pb, pc = abs(b - c), abs(a - c), abs(a + b - c - c)
            cur[i + k] = (f[i + k] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        left, up_left = bytes(cur[i:i + 4]), up
        i += 4
    return bytes(cur)


class Picture:
    """An 8-bit RGB or RGBA PNG without interlacing, which is what the test writes."""

    def __init__(self, data):
        if data[:8] != b"\x89PNG\r\n\x1a\n":
            raise ValueError("not a PNG")
        at, packed = 8, []
        while at < len(data):
            size, kind = struct.unpack(">I4s", data[at:at + 8])
            body = data[at + 8:at + 8 + size]
            if kind == b"IHDR":
                self.w, self.h, depth, color, _, _, lace = struct.unpack(">IIBBBBB", body)
                if depth != 8 or color not in (2, 6) or lace:
                    raise ValueError("this kind of PNG is not supported")
            elif kind == b"IDAT":
                packed.append(body)
            at += 12 + size
        raw = zlib.decompress(b"".join(packed))
        bpp = 4 if color == 6 else 3
        n = self.w * bpp
        low, high = int.from_bytes(b"\x7f" * n, "little"), int.from_bytes(b"\x80" * n, "little")
        rows, p = [], bytes(n)
        for y in range(self.h):
            start = y * (n + 1)
            kind, f = raw[start], raw[start + 1:start + 1 + n]
            if kind == 0:
                cur = f
            elif kind == 2:
                a, b = int.from_bytes(f, "little"), int.from_bytes(p, "little")
                cur = (((a & low) + (b & low)) ^ ((a ^ b) & high)).to_bytes(n, "little")
            elif kind == 4 and bpp == 4:
                cur = paeth_row(f, p, self.w)
            else:
                cur = bytearray(f)
                for i in range(n):
                    a, b = (cur[i - bpp] if i >= bpp else 0), p[i]
                    if kind == 1:
                        add = a
                    elif kind == 3:
                        add = (a + b) >> 1
                    else:
                        c = p[i - bpp] if i >= bpp else 0
                        pa, pb, pc = abs(b - c), abs(a - c), abs(a + b - c - c)
                        add = a if pa <= pb and pa <= pc else b if pb <= pc else c
                    cur[i] = (cur[i] + add) & 255
                cur = bytes(cur)
            rows.append(cur)
            p = cur
        flat = b"".join(rows)
        if bpp == 3:
            wide = bytearray(b"\xff" * (self.w * self.h * 4))
            for k in range(3):
                wide[k::4] = flat[k::3]
            flat = bytes(wide)
        self.pixels = memoryview(flat).cast("I")

    def colors(self, rect, scale, holes=()):
        """How often each colour occurs in a rect given in points."""
        def grid(r):
            return (max(0, int(r[0] * scale + 0.5)), max(0, int(r[1] * scale + 0.5)),
                    min(self.w, int(r[2] * scale + 0.5)), min(self.h, int(r[3] * scale + 0.5)))
        x0, y0, x1, y1 = grid(rect)
        holes = [grid(r) for r in holes]
        found = Counter()
        # Large text blocks are sampled: a few dozen rows show every colour that matters.
        step = max(1, (y1 - y0) // 60)
        for y in range(y0, y1, step):
            cuts = sorted((max(x0, a), min(x1, c)) for a, b, c, d in holes if b <= y < d and a < x1 and c > x0)
            x, line = x0, y * self.w
            for a, c in cuts:
                if a > x:
                    found.update(self.pixels[line + x:line + a].tolist())
                x = max(x, c)
            if x < x1:
                found.update(self.pixels[line + x:line + x1].tolist())
        return found

    def at(self, x, y):
        return rgb(self.pixels[min(self.h - 1, y) * self.w + min(self.w - 1, x)])


def rgb(pixel):
    return pixel & 255, pixel >> 8 & 255, pixel >> 16 & 255


@functools.lru_cache(maxsize=65536)
def luminance(color):
    r, g, b = ((c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4) for c in (v / 255 for v in color))
    return 0.2126 * r + 0.7152 * g + 0.0722 * b


def contrast(a, b):
    a, b = luminance(a), luminance(b)
    return (max(a, b) + 0.05) / (min(a, b) + 0.05)


def look(picture, scale, rect, color, holes=()):
    """(visible, contrast or None) for a text of this colour in this rect."""
    found = picture.colors(rect, scale, holes)
    if not found:
        return False, None
    back = rgb(found.most_common(1)[0][0])
    if tuple(color) == PLACEHOLDER or color[3] == 0:
        best = max(contrast(rgb(c), back) for c in found)
        return best > 1.5, best if best > 1.5 else None
    rest = 1 - color[3] / 255
    front = tuple(min(255, round(c + b * rest)) for c, b in zip(color, back))
    axis = [f - b for f, b in zip(front, back)]
    length = sum(v * v for v in axis)
    if length < 300:
        return False, None
    reach = 0.0
    for pixel in found:
        off = [c - b for c, b in zip(rgb(pixel), back)]
        t = sum(o * v for o, v in zip(off, axis)) / length
        if t > reach and sum((o - t * v) ** 2 for o, v in zip(off, axis)) < 2500:
            reach = t
    # Text that a dialog has dimmed goes past or never reaches its own colour.
    return reach > 0.45, contrast(front, back) if 0.6 <= reach <= 1.2 else None


# ---------------- languages ----------------

SPLIT = re.compile(r"\s·\s|\n|:\s|,\s|\s→\s")
STRONG = re.compile(r"\b(och|inte|från|är|för|på|eller|ännu|här|när|vad|igen|utan|också)\b", re.I)
# These languages use the letters themselves.
OWN_LETTERS = {"sv": "åäö", "de": "äö", "tr": "ö", "nl": "ö", "fr": "", "vi": ""}


def plain(text):
    """Without icons and the space around them."""
    return re.sub(r"[\ue000-\uf8ff]", "", text).strip()


def letters(text):
    return sum(c.isalpha() for c in text)


class Language:
    def __init__(self, catalog, english, language, seeds):
        ids = [item["id"] for item in catalog["languages"]]
        n, sv = ids.index(language), ids.index("sv")
        self.id = language
        self.names = {item["name"] for item in catalog["languages"]}
        self.own = OWN_LETTERS.get(language, "")
        self.right = {plain(row[n]) for row in catalog["messages"].values()}
        self.wrong = {plain(row[sv]) for row in catalog["messages"].values()} | {plain(text) for text in english}
        self.seeds = seeds
        self.long_seeds = sorted((s for s in seeds if len(s) >= 4), key=len, reverse=True)
        # Previews paint a whole message on one line.
        self.blob = "\n".join([*seeds, *(" ".join(s.split()) for s in seeds)])
        self.openings = sorted({p.strip() for s in seeds for p in s.split("{}") if letters(p) >= 12})
        self.seed_rules = [re.compile("(.+?)".join(map(re.escape, s.split("{}"))), re.S) for s in seeds if "{}" in s and letters(s) >= 12]
        def template(text):
            fixed = [part for part in re.split(r"\{\w+\}", text)]
            if len(fixed) < 2 or sum(map(letters, fixed)) < 6:
                return None
            return max(fixed, key=len), re.compile("(.+?)".join(map(re.escape, fixed)) + r"\Z", re.S)
        self.templates = [t for t in map(template, sorted(self.wrong)) if t]
        self.right_templates = [t for t in map(template, sorted(self.right)) if t]
        self.cache = {}

    def swedish(self, text):
        """None, "swedish" or "swedish-maybe"."""
        text = plain(text)
        if text not in self.cache:
            self.cache[text] = self.judge(text)
        return self.cache[text]

    def judge(self, text):
        if self.id == "sv" or letters(text) < 2 or text in self.right or text in self.names:
            return None
        ours = text in self.seeds or (len(text) >= 4 and text in self.blob)
        if text in self.wrong:
            return "swedish-maybe" if ours else "swedish"
        if ours:
            return None
        def matches(templates):
            return any(part in text and rule.match(text) for part, rule in templates)
        if matches(self.templates) and not matches(self.right_templates):
            return "swedish"
        # What is left when the test's own names and messages are taken out.
        rest = text
        for rule in self.seed_rules:
            rest = rule.sub(" ", rest)
        rest = self.without_cut_seed(rest)
        for seed in self.long_seeds:
            if seed in rest:
                rest = rest.replace(seed, " ")
        for part in map(str.strip, SPLIT.split(rest)):
            if letters(part) >= 4 and part in self.wrong and part not in self.right:
                return "swedish"
        if any(c in "åäö" and c not in self.own for c in rest.lower()) or STRONG.search(rest):
            return "swedish"
        return None

    def without_cut_seed(self, text):
        """A message that ends in an ellipsis: drop what is the start of one of the test's own."""
        head, dots, after = text.partition("…")
        if not dots:
            return text
        starts = [head.index(s) for s in self.openings if s in head]
        starts += [n for n in range(len(head) - 7) if head[n:].rstrip() in self.blob][:1]
        return head[:min(starts)] + " " + after if starts else text


def guess_language(catalog, texts):
    ids = [item["id"] for item in catalog["languages"]]
    owners = defaultdict(set)
    for row in catalog["messages"].values():
        for n, value in enumerate(row):
            owners[plain(value)].add(n)
    score = [0.0] * len(ids)
    for text in {plain(t) for t in texts}:
        for n in owners.get(text, ()):
            score[n] += 1 / len(owners[text])
    return ids[score.index(max(score))] if max(score) > 0 else "sv"


STRING = re.compile(r'r(#+)"(.*?)"\1|r"([^"]*)"|"((?:[^"\\]|\\.)*)"', re.S)


def rust_strings(source, functions=None):
    """String literals in a Rust file, or only in the named functions."""
    if functions is not None:
        blank = STRING.sub(lambda m: " " * len(m.group(0)), source)
        parts = []
        for name in functions:
            start = re.search(rf"\bfn {name}\b", blank)
            if not start:
                continue
            at = blank.index("{", start.end())
            depth, end = 0, at
            for end in range(at, len(blank)):
                depth += (blank[end] == "{") - (blank[end] == "}")
                if depth == 0:
                    break
            parts.append(source[at:end])
        source = "\n".join(parts)
    out = []
    for m in STRING.finditer(source):
        text = next(g for g in m.groups()[1:] if g is not None)
        if m.group(4) is not None:
            text = re.sub(r"\\\n\s*", "", text)
            text = re.sub(r"\\(.)", lambda e: {"n": "\n", "t": "\t"}.get(e.group(1), e.group(1)), text)
        out.append(text)
    return out


def seeded(root=ROOT):
    """Names, messages and logs that the test itself puts in: they are not interface text."""
    tests = root / "crates/jarvis-app/src"
    found = set()
    for name, functions in [("ui_tests/gallery.rs", None), ("ui_tests.rs", ["seed", "seed_accounts", "seed_jarvis", "dialogs"]),
                            ("ui_tests/threads.rs", ["seed_work"]), ("ui_tests/live.rs", ["start_turn"])]:
        path = tests / name
        if not path.exists():
            continue
        for text in rust_strings(path.read_text(encoding="utf-8"), functions):
            found.add(text)
            # Markdown, table cells, JSON values and the pieces around {} are painted one by one.
            bare = re.sub(r"\*\*|`|\[|\]\([^)]*\)|^#+ |^\d+\. |^- ", "", text, flags=re.M)
            found.add(bare)
            found.update(re.findall(r':"([^"]+)"', text))
            for piece in re.split(r"\n|\||\{\}", bare):
                found.add(piece)
    return {s.strip() for s in found if len(s.strip()) >= 2}


# ---------------- the rules ----------------

# How much a dialog darkens the page: its own two values and the one egui uses.
DIM = (100 / 255, 102 / 255, 170 / 255)


def open_dialog(data, picture, scale, controls):
    """The rect of an open dialog, or None."""
    for c in controls:
        if c["role"] in ("Dialog", "AlertDialog"):
            return c["rect"]
    if picture is None:
        return None
    # Without that node: the page is dimmed, so an undimmed panel colour only exists in the dialog.
    left = [picture.at(2, 2), picture.at(2, picture.h - 3)]
    right = [picture.at(picture.w - 3, 2), picture.at(picture.w - 3, picture.h - 3)]
    near = lambda a, b, by: all(abs(x - y) <= by for x, y in zip(a, b))
    best = None
    for sidebar, page, raised in (((241, 241, 246), (248, 248, 251), (255, 255, 255)), ((16, 17, 23), (9, 10, 15), (24, 25, 34))):
        for dim in DIM:
            faded_side, faded_page = (tuple(round(c * (1 - dim)) for c in s) for s in (sidebar, page))
            # A request over the page may colour the corners to the right.
            if not all(near(c, faded_side, 1) for c in left) and sum(near(c, faded_side, 2) or near(c, faded_page, 2) for c in left + right) < 3:
                continue
            for surface in (raised, page):
                found = colored(picture, scale, surface)
                if found and (best is None or width(found) * height(found) > width(best) * height(best)):
                    best = found
    return best


def colored(picture, scale, color):
    """The rect around everything painted in this colour, in points."""
    run = struct.pack("BBBB", *color, 255) * 12
    pixels, line = picture.pixels.obj, picture.w * 4
    xs, ys = [], []
    for y in range(0, picture.h, 4):
        row = pixels[y * line:(y + 1) * line]
        a = row.find(run)
        if a >= 0:
            xs += [a // 4, row.rfind(run) // 4 + 12]
            ys.append(y)
    return (min(xs) / scale - 1, min(ys) / scale - 4, max(xs) / scale + 1, max(ys) / scale + 4) if ys else None


def on_top(items, dialog):
    """Only what belongs to the open dialog. It is painted after the page and before any notice."""
    if dialog is None:
        return items
    last = len(items)
    while last and not center_inside(items[last - 1]["rect"], dialog):
        last -= 1
    first = last
    while first and center_inside(items[first - 1]["rect"], dialog):
        first -= 1
    return items[first:last]


def flows(a, b):
    """Do two texts follow each other on a line? The rect of a text that shares a line with others starts where
    the line starts and is as high as the line, so it covers its neighbours without touching them."""
    def lines(t):
        return height(t["rect"]) / (1.2 * (t.get("size") or 14))
    if lines(a) > 1.5 and lines(b) > 1.5 and all(abs(a["rect"][k] - b["rect"][k]) <= 1 for k in (0, 1)):
        return True
    for many, one in ((a, b), (b, a)):
        n = lines(many)
        if n > 1.5 and lines(one) <= 1.5:
            step = height(many["rect"]) / max(1, int(n + 0.2))
            middle = (one["rect"][1] + one["rect"][3]) / 2
            # The only line of a high row, or the first or last of several. The first can be higher than the rest.
            high = (height(many["rect"]) - 1.33 * (many.get("size") or 14)) / 2
            places = [many["rect"][1] + (high if n < 3.6 else step / 2), many["rect"][1] + step / 2, many["rect"][3] - step / 2] + [(many["rect"][1] + many["rect"][3]) / 2] * (n < 2.5)
            if min(abs(middle - p) for p in places) <= 3:
                return True
    return False


def short(text, n=90):
    text = " ".join(text.split())
    return text if len(text) <= n else text[:n - 1] + "…"


def spot(r):
    return "at {:.0f},{:.0f} size {:.0f}x{:.0f}".format(r[0], r[1], r[2] - r[0], r[3] - r[1])


def check(data, picture, language):
    """([(kind, text, detail)], number of texts whose contrast could not be measured)"""
    out = []
    window = (0.0, 0.0, *data["size"])
    scale = picture.w / data["size"][0] if picture else 1.0
    controls = []
    for c in data["controls"]:
        # accesskit gives pixels.
        controls.append({**c, "rect": tuple(v / scale for v in c["rect"])})
    bars = [c["rect"] for c in controls if c["role"] == "ScrollBar"]
    dialog = open_dialog(data, picture, scale, controls)
    texts = on_top([{**t, "rect": tuple(t["rect"]), "clip": tuple(t["clip"])} for t in data["texts"]], dialog)
    controls = on_top([c for c in controls if c["role"] in INTERACTIVE], dialog)
    fields = [c["rect"] for c in controls if c["role"] in FIELDS]
    disabled = [c["rect"] for c in controls if c.get("disabled")]

    seen = []
    unmeasured = 0
    for t in texts:
        rect, clip = t["rect"], cross(t["clip"], window)
        shown = cross(rect, clip)
        t["shown"] = shown
        size = t.get("size") or 14.0
        icon = not plain(t["text"])
        if width(shown) < 1 or height(shown) < 1:
            # Rows outside a scrolled list are often painted anyway. Outside the window nothing brings them back.
            sideways = width(shown) < 1 and not any(width(b) > height(b) for b in bars)
            if sideways and not inside(rect, window) and t["clip"][0] <= 1 and t["clip"][2] >= window[2] - 1:
                out.append(("clipped", t["text"], "outside the window " + spot(rect)))
            continue
        visible, ratio = look(picture, scale, shown, t["color"]) if picture else (True, None)
        t["visible"] = visible
        if not visible:
            unmeasured += 1
            continue
        seen.append(t)

        lost_x = max(clip[0] - rect[0], rect[2] - clip[2])
        lost_y = max(clip[1] - rect[1], rect[3] - clip[3])
        in_field = any(center_inside(shown, f) for f in fields)
        bar_below = any(width(b) > height(b) and b[0] < clip[2] and b[2] > clip[0] and clip[1] - 4 <= b[1] <= clip[3] + 24 for b in bars)
        whole_window = clip[1] <= 1 and clip[3] >= window[3] - 1
        if lost_x > 2 and not in_field and not bar_below:
            out.append(("clipped", t["text"], f"{lost_x:.0f} points are cut off at the side, {spot(rect)}"))
        elif lost_y > 3 and not in_field and (whole_window or height(clip) < min(height(rect), size * 1.2) - 2):
            # Everywhere else a text cut at the top or bottom is a list that scrolls.
            out.append(("clipped", t["text"], f"{lost_y:.0f} points are cut off in height, {spot(rect)}"))
        if t.get("cut"):
            unreadable = width(rect) < size * 2.2 and len(plain(t["text"])) > 4
            out.append(("clipped" if unreadable else "shortened", t["text"], "ends in an ellipsis, " + spot(rect)))
        if not icon and size < 11.95:
            out.append(("small-text", t["text"], f"{size:g} points, {spot(rect)}"))
        if ratio is None:
            unmeasured += 1
        elif not any(center_inside(shown, d) for d in disabled):
            need = 3.0 if icon or size >= 24 else 4.5
            if ratio < need - 0.02:
                out.append(("contrast", t["text"], f"{ratio:.2f}:1, needs {need:g}:1, {spot(rect)}"))

    seen.sort(key=lambda t: t["shown"][1])
    for i, a in enumerate(seen):
        for b in seen[i + 1:]:
            if b["shown"][1] >= a["shown"][3]:
                break
            both = cross(a["shown"], b["shown"])
            line = min(height(a["shown"]), height(b["shown"]), 1.3 * min(a.get("size") or 14, b.get("size") or 14))
            if width(both) <= 2 or height(both) <= line * 0.3 or (a["text"] == b["text"] and inside(a["shown"], b["shown"])) or flows(a, b):
                continue
            # Something may lie between them, such as a notice over the page.
            if picture and not all(
                width(both) * height(both) > 0.7 * width(x["shown"]) * height(x["shown"])
                or look(picture, scale, x["shown"], x["color"], [both])[0] for x in (a, b)):
                continue
            # A line in the middle of a paragraph can be short, and its rect is not.
            rows = max(height(x["shown"]) / (1.3 * (x.get("size") or 14)) for x in (a, b))
            note = " (one has several lines, check the picture)" if rows > 1.7 else ""
            out.append(("text-overlap", f"{short(a['text'], 40)} / {short(b['text'], 40)}", f"{width(both):.0f}x{height(both):.0f} points, {spot(both)}{note}"))

    boxes = []
    for c in controls:
        r, label = c["rect"], c.get("label") or ""
        # Newer files keep the value apart, so that a field without a name can be told from its text.
        if not re.search(r"\w", plain(label)):
            out.append(("no-label", c["role"], f"label {label!r}, value {short(str(c.get('value') or ''), 30)!r}, {spot(r)}"))
        if width(cross(r, window)) < 1 or height(cross(r, window)) < 1:
            continue
        if width(r) < 23.5 or height(r) < 23.5:
            out.append(("small-link" if c["role"] == "Link" and height(r) >= 14 else "small-control", label or c["role"], f"{c['role']}, {spot(r)}"))
        # Controls carry no clip. The text painted in one tells what part of it is in view, and a row that is
        # scrolled away is not painted, whatever else is painted in that place.
        within = [t for t in texts if center_inside(t["rect"], r) and width(t["rect"]) <= width(r) + 2]
        words = [t for t in within if plain(t["text"])]
        own = [t for t in words if plain(t["text"]).rstrip("…") in label] if words else within
        if own:
            clip = min((t["clip"] for t in own), key=lambda c: width(c) * height(c))
            box = cross(cross(r, clip), window)
            if width(box) > 1 and height(box) > 1:
                boxes.append((box, c["role"], label))
    boxes.sort()
    for i, (a, role_a, label_a) in enumerate(boxes):
        for b, role_b, label_b in boxes[i + 1:]:
            if b[0] >= a[2] - 2:
                break
            both = cross(a, b)
            if width(both) > 2 and height(both) > 2 and not inside(a, b) and not inside(b, a):
                out.append(("control-overlap", f"{short(label_a, 40)} / {short(label_b, 40)}", f"{role_a} and {role_b}, {width(both):.0f}x{height(both):.0f} points, {spot(both)}"))

    if language:
        said = [(t["text"], spot(t["rect"])) for t in seen] + [(c.get("label") or "", "screen reader name, " + spot(c["rect"])) for c in controls]
        done = set()
        for text, where in said:
            kind = language.swedish(text)
            if kind and plain(text) not in done:
                done.add(plain(text))
                out.append((kind, text, where))
    return out, unmeasured


# ---------------- running and reporting ----------------

@functools.lru_cache(maxsize=None)
def language_rules(language):
    read = lambda name: json.loads((ROOT / "locales" / name).read_text(encoding="utf-8"))
    return Language(read("translations.json"), read("english.json"), language, frozenset(seeded()))


def work(job):
    path, language = Path(job[0]), job[1]
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        image, note = path.with_suffix(".png"), None
        picture = None
        try:
            picture = Picture(image.read_bytes())
        except (OSError, ValueError, zlib.error, struct.error) as error:
            note = f"no picture to compare with ({error}), contrast and hidden text were not checked"
        found, unmeasured = check(data, picture, language_rules(language))
        return str(path), found, unmeasured, note
    except (OSError, ValueError, KeyError, TypeError) as error:
        return str(path), [], 0, f"could not be read: {type(error).__name__}: {error}"


def report(results, languages, seconds):
    """(short summary, full list)"""
    kinds = defaultdict(lambda: defaultdict(list))
    total = Counter()
    for path, found, _, _ in results:
        name = f"{Path(path).parent.name}/{Path(path).stem}"
        for kind, text, detail in found:
            total[kind] += 1
            kinds[kind][short(plain(text) or repr(text))].append((name, detail))
    order = sorted(total, key=lambda k: (-WEIGHT[k], -total[k]))
    head = [f"{len(results)} pictures in {len(languages)} folders, {sum(total.values())} findings, {seconds:.1f} s"]
    head += [f"  {Path(folder).name}: {language}" for folder, language in languages]
    head += [f"  {total[k]:5}  {k} ({len(kinds[k])} different)" for k in order]
    head += [f"  {sum(r[2] for r in results)} texts were hidden, dimmed or faded, so their contrast was not measured"]
    notes = [f"  {r[0]}: {r[3]}" for r in results if r[3]]
    head += [f"  {len(notes)} files with a problem, see the list"] if notes else []

    body = ["", "PROBLEMS WITH FILES", *notes] if notes else []
    for kind in order:
        body += ["", f"== {kind}: {total[kind]} =="]
        for text, places in sorted(kinds[kind].items(), key=lambda x: (-len(x[1]), x[0])):
            pictures = sorted({p for p, _ in places})
            more = f" and {len(pictures) - 3} more" if len(pictures) > 3 else ""
            body.append(f"{len(places):4}x {text}\n        {places[0][1]}\n        {', '.join(pictures[:3])}{more}")
    body += ["", "== per picture, worst first =="]
    weigh = lambda r: -sum(WEIGHT[k] for k, _, _ in r[1])
    for path, found, _, _ in sorted(results, key=lambda r: (weigh(r), r[0])):
        if not found:
            continue
        body.append(f"\n{Path(path).parent.name}/{Path(path).stem}: {len(found)}")
        body += [f"  {kind:15} {short(plain(text) or repr(text), 70)} | {detail}" for kind, text, detail in sorted(found, key=lambda f: -WEIGHT[f[0]])]
    return "\n".join(head), "\n".join(head + body) + "\n"


def run(folders, out):
    started = time.monotonic()
    catalog = json.loads((ROOT / "locales/translations.json").read_text(encoding="utf-8"))
    known = {item["id"] for item in catalog["languages"]}
    jobs, languages = [], []
    for given in folders:
        folder, _, language = given.rpartition("=") if given.rpartition("=")[2] in known else (given, "", "")
        files = sorted(Path(folder).glob("*.json"))
        if not files:
            print(f"no .json files in {folder}", file=sys.stderr)
            return 2
        if not language:
            texts = []
            for file in files[:12]:
                try:
                    texts += [t["text"] for t in json.loads(file.read_text(encoding="utf-8"))["texts"]]
                except (OSError, ValueError, KeyError, TypeError):
                    pass  # The worker reports the file.
            language = guess_language(catalog, texts)
        languages.append((folder, language))
        jobs += [(str(file), language) for file in files]
    with multiprocessing.Pool(min(WORKERS, len(jobs))) as pool:
        results = pool.map(work, jobs, chunksize=4)
    summary, full = report(results, languages, time.monotonic() - started)
    print(summary)
    if out:
        Path(out).write_text(full, encoding="utf-8")
        print(f"full list: {out}")
    return 0


# ---------------- self-test ----------------

def write_png(w, h, pixel, alpha=True, filters=(0,)):
    """A PNG that uses the given row filters in turn."""
    bpp = 4 if alpha else 3
    rows = [b"".join(bytes(pixel(x, y))[:bpp] for x in range(w)) for y in range(h)]
    raw, p = bytearray(), bytes(w * bpp)
    for y, row in enumerate(rows):
        kind = filters[y % len(filters)]
        raw.append(kind)
        if kind == 0:
            raw += row
            p = row
            continue
        for i, v in enumerate(row):
            a, b, c = (row[i - bpp] if i >= bpp else 0), p[i], (p[i - bpp] if i >= bpp else 0)
            near = min((a, b, c), key=lambda q: (abs(a + b - c - q)))
            raw.append((v - (0, a, b, (a + b) >> 1, near)[kind]) & 255)
        p = row
    chunk = lambda kind, body: struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))
    header = struct.pack(">IIBBBBB", w, h, 8, 6 if alpha else 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(bytes(raw))) + chunk(b"IEND", b"")


def self_test():
    ink, grey, white = (20, 20, 30, 255), (170, 170, 170, 255), (255, 255, 255, 255)

    # The reader gives back what was written, with every filter, flat areas and noise.
    def noise(x, y):
        return (x * 7 % 256, (x * y) % 256, 90, 255) if 10 < x < 30 else ink if (x // 9 + y // 7) % 3 == 0 else white
    for alpha in (True, False):
        picture = Picture(write_png(61, 43, noise, alpha, range(5)))
        assert all(picture.at(x, y) == noise(x, y)[:3] for y in range(43) for x in range(61)), "PNG reader"
    assert abs(contrast((0, 0, 0), (255, 255, 255)) - 21) < 0.01

    def text(s, rect, clip=(0, 0, 400, 300), size=14, color=ink, cut=False):
        return {"text": s, "rect": list(rect), "clip": list(clip), "size": size, "color": list(color), "cut": cut}

    def control(role, label, rect, disabled=False):
        return {"role": role, "label": label, "rect": list(rect), "disabled": disabled}

    def paint(texts, scale=1, hidden=()):
        """Vertical stems in the text's own colour, like letters."""
        def pixel(x, y):
            for t in reversed(texts):
                r, c = t["rect"], t["clip"]
                px, py = x / scale, y / scale
                if t["text"] not in hidden and r[0] <= px < r[2] and r[1] + 3 <= py < r[3] - 3 and c[0] <= px < c[2] and c[1] <= py < c[3] and int(px) % 4 == 0:
                    return tuple(t["color"])
            return white
        return Picture(write_png(400 * scale, 300 * scale, pixel))

    def kinds(texts, controls=(), language=None, scale=1, hidden=()):
        found, _ = check({"size": [400, 300], "texts": texts, "controls": list(controls)}, paint(texts, scale, hidden), language)
        return Counter(k for k, _, _ in found)

    good = text("Hello there", (20, 20, 100, 38))
    assert not kinds([good], [control("Button", "Hello", (10, 10, 110, 44))]), "a good picture has no findings"

    assert kinds([text("Too wide", (350, 20, 450, 38))])["clipped"] == 1
    assert kinds([text("Column", (100, 20, 240, 38), clip=(100, 0, 200, 300))])["clipped"] == 1
    assert kinds([text("Below", (20, 290, 100, 308))])["clipped"] == 1
    assert not kinds([text("Scrolled", (20, 190, 100, 208), clip=(0, 50, 400, 200))]), "a list may be cut at its edge"
    bar = control("ScrollBar", None, (100, 296, 200, 300))
    assert not kinds([text("Column", (100, 20, 240, 38), clip=(100, 0, 200, 300))], [bar]), "a sideways scroll bar reaches it"
    assert kinds([text("A long name", (20, 20, 44, 38), cut=True)])["clipped"] == 1
    assert kinds([text("A long name", (20, 20, 90, 38), cut=True)]) == {"shortened": 1}

    pair = [text("One", (20, 20, 100, 38)), text("Two", (60, 24, 140, 42), color=(160, 30, 30, 255))]
    assert kinds(pair)["text-overlap"] == 1
    assert not kinds(pair, hidden=("One",)), "a text that is not in the picture overlaps nothing"
    assert not kinds([good, text("Next row", (20, 38, 100, 56))])
    assert not kinds([text("Lead", (20, 20, 60, 56)), text("· reviewer", (20, 20, 140, 56))]), "two texts that share a line"
    assert not kinds([text("Busy", (30, 20, 60, 38)), text("It did not answer", (20, 20, 200, 56))])
    assert not kinds([text("Busy", (40, 28, 70, 44), size=12), text("It did not answer", (20, 20, 200, 52), size=12)]), "one line in a high row"
    assert kinds([text("Busy", (30, 40, 60, 58)), text("Four lines of text", (20, 20, 100, 92))])["text-overlap"] == 1
    assert kinds([text("Busy", (30, 25, 60, 43)), text("It did not answer", (20, 20, 200, 56))])["text-overlap"] == 1

    assert kinds([], [control("Button", "x", (10, 10, 30, 40))]) == {"small-control": 1}
    assert not kinds([], [control("Button", "x", (20, 20, 80, 80))], scale=2), "controls are in pixels"
    assert kinds([], [control("Link", "more", (10, 10, 60, 28))]) == {"small-link": 1}
    assert kinds([], [control("Button", "\ue123", (10, 10, 50, 50)), control("TextInput", None, (10, 60, 90, 90))]) == {"no-label": 2}
    assert not kinds([], [control("Label", "", (10, 10, 12, 12))])
    a, b = text("Aaaa", (20, 20, 60, 38)), text("Bbbb", (90, 20, 130, 38))
    assert kinds([a, b], [control("Button", "Aaaa", (10, 10, 85, 44)), control("Button", "Bbbb, new", (75, 10, 140, 44))]) == {"control-overlap": 1}
    assert not kinds([a, b], [control("Button", "Aaaa, open", (5, 5, 200, 60)), control("Button", "Bbbb", (75, 10, 140, 44))]), "a button in a row"
    row = text("Row", (20, 48, 60, 66), clip=(0, 0, 400, 40))
    assert not kinds([a, row], [control("Button", "Aaaa", (10, 10, 85, 44)), control("Button", "Row", (5, 40, 200, 74))]), "a row that is scrolled away"
    assert not kinds([a], [control("Button", "Aaaa", (10, 10, 85, 44)), control("Button", "Gone", (5, 14, 200, 50))]), "a row that is not painted"

    assert kinds([text("Tiny", (20, 20, 60, 36), size=10)]) == {"small-text": 1}
    assert kinds([text("Pale", (20, 20, 90, 38), color=grey)]) == {"contrast": 1}
    assert not kinds([text("Pale", (20, 20, 90, 38), color=grey)], [control("Button", "Pale", (10, 10, 100, 44), True)]), "disabled"
    assert not kinds([text("\ue123", (20, 20, 40, 38), color=(140, 140, 140, 255))]), "icons need 3:1"

    # A dialog: what lies under it is not judged, with and without its node in the file.
    page, title = text("Page", (150, 100, 230, 118), color=grey), text("Title", (150, 104, 200, 122))
    outside = text("Edge", (380, 20, 440, 38))
    node = control("Dialog", None, (100, 80, 300, 220))
    assert not kinds([page, outside, title], [node]) and kinds([page, outside, title])["clipped"] == 1
    def dimmed(x, y):
        return white if 100 <= x < 300 and 80 <= y < 220 else (145, 145, 148, 255)
    found = open_dialog({}, Picture(write_png(400, 300, dimmed)), 1.0, [])
    assert found and all(abs(a - b) <= 5 for a, b in zip(found, (100, 80, 300, 220))), found
    def dark(x, y):
        return (9, 10, 15, 255) if 100 <= x < 300 and 80 <= y < 220 else (10, 10, 14, 255) if x < 60 else (60, 50, 40, 255)
    found = open_dialog({}, Picture(write_png(400, 300, dark)), 1.0, [])
    assert found and all(abs(a - b) <= 5 for a, b in zip(found, (100, 80, 300, 220))), found

    catalog = {"languages": [{"id": "en", "name": "English"}, {"id": "sv", "name": "Svenska"}, {"id": "de", "name": "Deutsch"}],
               "messages": {"Save": ["Save", "Spara", "Speichern"], "Team": ["Team", "Team", "Team"], "{n} tasks left": ["{n} tasks left", "{n} uppgifter kvar", "{n} Aufgaben übrig"],
                            "Error": ["Error", "Fel", "Fehler"]}}
    rules = Language(catalog, {"Lös upp": "Unpin"}, "en", frozenset({"Nätkod", "Fel", "Gör klart det här idag", "Jag har startat trådar: {} och {}. Vänta nu.", "Hela svaret\n\när på flera rader"}))
    for said, kind in [("Spara", "swedish"), ("\ue123 Spara", "swedish"), ("Save", None), ("Team", None), ("Svenska", None), ("3 uppgifter kvar", "swedish"),
                       ("3 tasks left", None), ("Lös upp", "swedish"), ("Välj mapp", "swedish"), ("Nätkod", None), ("Open Nätkod", None), ("Nätkod · Spara", "swedish"),
                       ("Fel", "swedish-maybe"), ("klart det här", None), ("mall och text", "swedish"),
                       ("Jag har startat trådar: Ett och Två. Vänta nu.", None), ("Anton: Jag har startat trådar: Ett och Tv…", None), ("Nätkod · Hela svaret är på fl…", None),
                       ("Välj vad du vill ändra…", "swedish")]:
        assert rules.swedish(said) == kind, (said, rules.swedish(said))
    german = Language(catalog, {}, "de", frozenset())
    assert german.swedish("Schließen für später") is None and german.swedish("Stäng på") == "swedish"
    assert Language(catalog, {}, "sv", frozenset()).swedish("Spara") is None
    assert guess_language(catalog, ["Speichern", "Team", "x"]) == "de"
    assert kinds([text("Spara", (20, 20, 70, 38))], language=rules) == {"swedish": 1}

    source = 'fn a() { say("Hej {}", r#"{"command":"npm run"}"#); }\nfn b() { let s = "inte \\"med\\""; }'
    assert rust_strings(source, ["a"]) == ["Hej {}", '{"command":"npm run"}'] and rust_strings(source)[-1] == 'inte "med"'
    if (ROOT / "crates/jarvis-app/src/ui_tests/gallery.rs").exists():
        own = seeded()
        assert {"Fixa exportknappen", "Shaders kompileras om, också när inget har ändrats.", "netcode"} <= own, "the test's own data"

    results = [("shots/x.json", [("clipped", "Hello", "here"), ("shortened", "Hi", "there")], 1, None), ("shots/y.json", [], 0, "broken")]
    summary, full = report(results, [("shots", "en")], 0.1)
    assert "2 findings" in summary and full.index("== clipped") < full.index("== shortened") and "broken" in full
    print("self-test ok")
    return 0


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("folders", nargs="*", metavar="FOLDER[=language]")
    parser.add_argument("--out", help="write the full list to this file")
    parser.add_argument("--self-test", action="store_true", help="check every rule on made-up data")
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    if not args.folders:
        parser.error("give at least one folder")
    return run(args.folders, args.out)


if __name__ == "__main__":
    sys.exit(main())

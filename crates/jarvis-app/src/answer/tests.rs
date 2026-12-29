use super::markdown::{self, parse, plain, Block, Tint, BOLD, CODE, ITALIC, STRIKE};
use super::*;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use jarvis_core::model::{Message, USER};
use jarvis_core::stream::State;

/// The text with its styles as short tags, so that a case fits on one line.
fn tagged(src: &str) -> String {
    let text = markdown::inline(src);
    let mut out = String::new();
    for (range, style) in &text.spans {
        let tags: String = [(BOLD, 'b'), (ITALIC, 'i'), (STRIKE, 's'), (CODE, 'c')].iter().filter(|(flag, _)| style & flag != 0).map(|(_, tag)| tag).collect();
        let part = &text.text[range.clone()];
        out += &if tags.is_empty() { part.to_owned() } else { format!("<{tags}:{part}>") };
    }
    for link in &text.links {
        let label: String = text.text.chars().skip(link.chars.start).take(link.chars.len()).collect();
        out += &format!(" [{label}={}]", link.url);
    }
    out
}

/// The blocks as an outline.
fn outline(blocks: &[Block]) -> String {
    blocks.iter().map(|block| match block {
        Block::Text(t) => format!("p({})", t.text.replace('\n', "/")),
        Block::Heading(level, t) => format!("h{level}({})", t.text),
        Block::Code { lang, code, .. } => format!("code[{lang}]({})", code.replace('\n', "/")),
        Block::Quote(inner, _) => format!("quote({})", outline(inner)),
        Block::List(items, _) => format!("list({})", items.iter().map(|item| {
            format!("{}{}", item.number.map_or("-".into(), |n| n.to_string()), outline(&item.blocks))
        }).collect::<Vec<_>>().join(" ")),
        Block::Table(t) => format!("table({})", t.rows.iter().map(|row| cells(row)).collect::<Vec<_>>().join("; ")),
        Block::Rule => "rule".into(),
    }).collect::<Vec<_>>().join(" ")
}

fn cells(row: &[Inline]) -> String {
    row.iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join("|")
}

#[test]
fn styles_work_inside_each_other() {
    for (src, want) in [
        ("a **b *c* d** e", "a <b:b ><bi:c><b: d> e"),
        ("***both*** and ~~old **bold**~~", "<bi:both> and <s:old ><bs:bold>"),
        ("_x_ snake_case_name __y__", "<i:x> snake_case_name <b:y>"),
        ("`a*b*` and `` a`b ``", "<c:a*b*> and <c:a`b>"),
        ("**`code` in bold**", "<bc:code><b: in bold>"),
        ("2 * 3 * 4 and 5~6~7", "2 * 3 * 4 and 5~6~7"),
        (r"\*not* C:\.git \\server\share R:\Program", r"*not* C:\.git \\server\share R:\Program"),
        (r"R:\work\_build and D:\*.rs (C:\#a) \\server\_x a\_b", r"R:\work\_build and D:\*.rs (C:\#a) \\server\_x a_b"),
        ("これは**「重要」**です", "これは<b:「重要」>です"),
        ("one<br>two <div>", "one\ntwo <div>"),
        // Not finished yet.
        ("**half `co [li](https://ex", "**half `co [li](https://ex [https://ex=https://ex/]"),
    ] {
        assert_eq!(tagged(src), want, "{src}");
    }
}

#[test]
fn blocks_work_inside_each_other() {
    for (src, want) in [
        ("# A\ntext\nmore\n## B ##\n#hash C#", "h1(A) p(text/more) h2(B) p(#hash C#)"),
        ("- a\n  - b\n    1. c\n- d", "list(-p(a) list(-p(b) list(1p(c))) -p(d))"),
        ("3. a\n   more\n\n   para\n4. b\n9. c", "list(3p(a/more) p(para) 4p(b) 9p(c))"),
        ("1. a\n1. b\n1. c", "list(1p(a) 2p(b) 3p(c))"),
        ("1. a\n  - less room\n2. b", "list(1p(a) list(-p(less room)) 2p(b))"),
        ("> q\n> - x\n> > deep\n\nafter", "quote(p(q) list(-p(x)) quote(p(deep))) p(after)"),
        ("a\n---\nb\n***", "p(a) rule p(b) rule"),
        ("```rust\nfn a() {\n\n    1\n}\n```\nend", "code[rust](fn a() {//    1/}) p(end)"),
        ("- do:\n  ```sh\n  ls\n  ```\n- next", "list(-p(do:) code[sh](ls) -p(next))"),
        ("- a\n  - ```sh\n    ls\n    ```\n- b\n\n## After", "list(-p(a) list(-code[sh](ls)) -p(b)) h2(After)"),
        ("| a | b |\n|:-:|--:|\n| 1 | `x \\| y` |\n| only |\nend", "table(a|b; 1|x | y; only) p(end)"),
        // Not finished yet, or damaged.
        ("```py\nprint(1", "code[py](print(1)"),
        ("| a | b |", "p(| a | b |)"),
        ("| a | b |\n|--", "table(a|b)"),
        ("| a | b |\n|---|---|\n| 1", "table(a|b; 1)"),
        ("| a |\n|---|\n| 1 | extra |", "table(a; 1|extra)"),
        ("the year\n2024. was good", "p(the year/2024. was good)"),
    ] {
        assert_eq!(outline(&parse(src)), want, "{src}");
    }
    let Some(Block::Table(t)) = parse(&format!("|a|\n|-|\n{}", "|x".repeat(500))).pop() else { panic!() };
    assert_eq!(t.rows[1].len(), 64);
    assert_eq!(cells(&t.rows[1]).matches('x').count(), 500);
    let Some(Block::Table(t)) = parse("|a|b|c|\n|:-:|--:|---|").pop() else { panic!() };
    assert_eq!(t.align, [Align::Center, Align::Right, Align::Left]);
}

/// Every word that was written, also in damaged text, is somewhere in the answer.
fn keeps_words(src: &str) {
    let all = parse(src).iter().map(|b| plain(b) + "\n" + &addresses(b)).collect::<String>();
    for word in src.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.starts_with('w')) {
        assert!(all.contains(word), "{word} is gone from {src:?}: {all:?}");
    }
}

fn addresses(block: &Block) -> String {
    let of = |t: &Inline| t.links.iter().map(|l| l.url.clone() + "\n").collect::<String>();
    let each = |blocks: &[Block]| blocks.iter().map(addresses).collect::<String>();
    match block {
        Block::Text(t) | Block::Heading(_, t) => of(t),
        Block::Quote(inner, _) => each(inner),
        Block::List(items, _) => items.iter().map(|i| each(&i.blocks)).collect(),
        Block::Table(t) => t.rows.iter().flatten().map(of).collect(),
        Block::Code { .. } | Block::Rule => String::new(),
    }
}

const RICH: &str = "# w1 w2\nw3 **w4 *w5*** `w6`\n\n1. w7\n   - w8 [w9](https://w10.example/w11)\n2. w12\n\n> w13\n> | w14 | w15 |\n> |---|:-:|\n> | w16 | ~~w17~~ |\n\n```w18\nw19 \u{1f600}\n```\n---\n[w20](file:///w21) w22 مرحبا w23 <w24> ![w25](https://w26.example)";

#[test]
fn half_written_and_damaged_text_never_hides_words() {
    for (at, _) in RICH.char_indices() { keeps_words(&RICH[..at]); }
    keeps_words(RICH);
    let parts = ["**", "*", "_", "`", "```", "~~", "[", "](", ")", "![", "|", "\n|---|---|\n", "\n", "\n\n", "\n- ", "\n1. ", "\n> ", "\n# ", "    ", "\t", "\\",
        "<", ">", "---", "https://", "\"", " ", "é", "界", "\u{1f468}\u{200d}\u{1f469}", "م", "\r\n", "\0", ":", "|:-:|"];
    let mut seed = 7_u64;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize % n
    };
    for _ in 0..20_000 {
        let mut src = String::new();
        for word in 0..random(24) {
            src += parts[random(parts.len())];
            // A title in quotes after an address is the one thing that is left out.
            if random(2) == 0 && !src.contains("](") { src += &format!("w{word}"); }
        }
        keeps_words(&src);
    }
}

#[test]
fn hostile_text_is_read_in_a_moment() {
    let many = |s: &str| s.repeat(60_000 / s.len());
    for src in [many("*a "), many("**a_"), many("_*"), many("["), many("[a]("), many("![a"), many("![](x)"), many("`a``b```"), many("> "), many(">"), many("- "),
        many("|"), many("|-"), many("| a "), many("1. "), many("a\n    b\n"), many("https://a.b/("), many("<"), many("\\"), many("~~"), many("- a\n\n"), many("```\n"),
        "- ".repeat(50) + &many("a\n"), many("| a | b |\n|---|---|\n"), format!("|{}\n|{}\n{}", many("a|"), many("-|"), many("x|\n"))] {
        let start = std::time::Instant::now();
        std::hint::black_box(parse(&src));
        let time = start.elapsed();
        assert!(time.as_secs_f32() < 5., "{:?} took {time:?}", &src[..12]);
    }
}

#[test]
fn only_web_and_mail_addresses_open() {
    for good in ["https://example.com/a?b=c#d", "HTTP://example.com", "http://192.168.1.4:8080/x", "mailto:a.b@example.com", "mailto:a@example.com?subject=Hi%20there"] {
        assert!(markdown::safe(good).is_some(), "{good}");
    }
    for bad in ["file:///C:/folder/program", "C:\\folder\\program", "\\\\server\\share\\program", "javascript:example()", "ms-settings:", "some-app:open?x=1",
        "data:text/plain,x", "https:example.com", "https:\\\\example.com", "https://", "https://user@example.com", "https:\x2f/bank.example:word@other.example", "ftp://example.com",
        "//example.com", "example.com", "src/main.rs", "https://exa mple.com", "https://a.example/\u{7}", "mailto:", "mailto:a@example.com?attach=file", "mailto:a@b.example\"x", "mailto:-x@b.example", "mailto:a%0A@b.example", ""] {
        assert!(markdown::safe(bad).is_none(), "{bad}");
    }
    assert!(markdown::safe(&format!("https://a.example/{}", "x".repeat(3_000))).is_none());
}

#[test]
fn a_link_that_names_another_address_shows_where_it_leads() {
    for (src, want) in [
        ("[the guide](https://a.example/x)", "the guide [the guide=https://a.example/x]"),
        ("[a.example](https://www.a.example/)", "a.example [a.example=https://www.a.example/]"),
        ("[Node.js](https://nodejs.org) [settings.json](https://a.example/b)", "Node.js settings.json [Node.js=https://nodejs.org/] [settings.json=https://a.example/b]"),
        ("[main.rs](https://a.example/src/main.rs)", "main.rs [main.rs=https://a.example/src/main.rs]"),
        ("[bank.example](https://other.example/)", "bank.example (https://other.example/) [https://other.example/=https://other.example/]"),
        ("[**https://bank.example/a**](https://other.example)", "<b:https://bank.example/a> (https://other.example/) [https://other.example/=https://other.example/]"),
        ("[bank.example/a](https://bank.example/b)", "bank.example/a (https://bank.example/b) [https://bank.example/b=https://bank.example/b]"),
        ("[help@bank.example](mailto:x@other.example)", "help@bank.example (mailto:x@other.example) [mailto:x@other.example=mailto:x@other.example]"),
        // The browser reads this name as xn--..., so it is another address.
        ("[b\u{430}nk.example](https://bank.example)", "b\u{430}nk.example (https://bank.example/) [https://bank.example/=https://bank.example/]"),
        // A line break in the text, other signs around the name, and an address that is only almost one.
        ("[https://bank.example<br>.other.example/](https://bank.example.other.example/)", "https://bank.example\n.other.example/ (https://bank.example.other.example/) [https://bank.example.other.example/=https://bank.example.other.example/]"),
        ("[bank.example's page](https://other.example)", "bank.example's page (https://other.example/) [https://other.example/=https://other.example/]"),
        ("[sign in,bank.example](https://other.example)", "sign in,bank.example (https://other.example/) [https://other.example/=https://other.example/]"),
        ("[bank.example-login](https://other.example)", "bank.example-login (https://other.example/) [https://other.example/=https://other.example/]"),
        ("[bank.example:443443](https://other.example)", "bank.example:443443 (https://other.example/) [https://other.example/=https://other.example/]"),
        ("[https:/bank.example/](https://other.example)", "https:/bank.example/ (https://other.example/) [https://other.example/=https://other.example/]"),
        ("[bank。example](https://other.example)", "bank。example (https://other.example/) [https://other.example/=https://other.example/]"),
        // A look-alike letter in the address itself.
        ("https://b\u{430}nk.example/", "https://b\u{430}nk.example/ (https://xn--bnk-6cd.example/) [https://xn--bnk-6cd.example/=https://xn--bnk-6cd.example/]"),
        // Versions and the address itself are fine.
        ("[v1.2.3 of a.example/b_(c)](https://a.example/b_(c))", "v1.2.3 of a.example/b_(c) [v1.2.3 of a.example/b_(c)=https://a.example/b_(c)]"),
        ("[open](file:///C:/x) [notes](docs/a.md)", "open (file:///C:/x) notes (docs/a.md)"),
        ("[](https://a.example)", "https://a.example/ [https://a.example/=https://a.example/]"),
        ("![a cat](https://a.example/cat.png)", "a cat [a cat=https://a.example/cat.png]"),
        ("See https://a.example/b_(c), or <https://b.example>.", "See https://a.example/b_(c), or https://b.example. [https://a.example/b_(c)=https://a.example/b_(c)] [https://b.example=https://b.example/]"),
        ("参照 https://a.example/x。次", "参照 https://a.example/x。次 [https://a.example/x=https://a.example/x]"),
        ("https://bank.example@other.example/", "https://bank.example@other.example/"),
    ] {
        assert_eq!(tagged(src), want, "{src}");
    }
}

#[test]
fn code_is_coloured_by_language() {
    let tint = |lang: &str, code: &str, part: &str| {
        let Some(Block::Code { tints, .. }) = parse(&format!("```{lang}\n{code}\n```")).pop() else { panic!() };
        assert_eq!(tints.iter().map(|(r, _)| &code[r.clone()]).collect::<String>(), code, "colouring changed the code");
        let at = code.find(part).unwrap();
        tints.iter().find(|(r, _)| r.contains(&at)).unwrap().1
    };
    let rust = "let life: &'a str = \"// no\"; // 12 yes";
    assert_eq!(tint("rust", rust, "let"), Tint::Keyword);
    assert_eq!(tint("rust", rust, "life"), Tint::Plain);
    assert_eq!(tint("rust", rust, "// no"), Tint::Text);
    assert_eq!(tint("rust", rust, "12"), Tint::Comment);
    assert_eq!(tint("python", "x = 'it\\'s' # c", "s'"), Tint::Text);
    assert_eq!(tint("json", "{\"a\": 12.5}", "12"), Tint::Number);
    assert_eq!(tint("sql", "SELECT 1 -- x", "SELECT"), Tint::Keyword);
    assert_eq!(tint("diff", " a\n-b\n+c", "-b"), Tint::Removed);
    assert_eq!(tint("", "let 1", "let"), Tint::Plain);
}

#[test]
fn colours_are_readable_on_the_code_background() {
    for c in [LIGHT, DARK] {
        for (name, ink) in [("ink", c.ink), ("comment", c.ink3), ("text", c.green), ("number", c.ochre), ("keyword", c.blue), ("removed", c.red), ("link", c.accent_ink)] {
            let ratio = crate::theme::type_tests::contrast(ink, c.sunken);
            assert!(ratio >= 4.5, "{name}: {ratio}");
        }
    }
}

// ---------------- drawn ----------------

fn window(text: &str, width: f32, height: f32) -> Harness<'static, String> {
    let mut h = Harness::builder().with_size(vec2(width, height)).with_context_setup(crate::theme::install).build_ui_state(|ui, text: &mut String| {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| show(ui, "one", text, false));
        open_clicked(ui.ctx()).1.unwrap();
    }, text.to_owned());
    h.run_steps(3);
    h
}

fn copied<S>(h: &Harness<'_, S>) -> Option<String> {
    h.output().platform_output.commands.iter().find_map(|c| match c { egui::OutputCommand::CopyText(t) => Some(t.clone()), _ => None })
}

#[test]
fn a_click_opens_a_web_link_and_nothing_else() {
    let mut h = window("Read [the guide](https://a.example/x), [run](file:///C:/x) or [bank.example](https://other.example).", 700., 200.);
    let opened = || OPENED.with_borrow_mut(std::mem::take);
    let link = h.get_by_role_and_label(Role::Link, "the guide").rect().center();
    h.hover_at(link);
    h.run_steps(60);
    assert!(h.query_by_label("https://a.example/x").is_some(), "the address is not shown on hover");
    assert!(opened().is_empty());
    h.get_by_role_and_label(Role::Link, "the guide").click();
    h.run_steps(3);
    assert_eq!(opened(), ["https://a.example/x"]);
    // The words in front of a misleading or blocked address do nothing.
    assert!(h.query_by_label_contains("run (file:///C:/x) or bank.example (https://other.example/)").is_some());
    assert_eq!(h.query_all_by_role(Role::Link).count(), 2);
    let end = h.get_by_role_and_label(Role::Link, "https://other.example/").rect();
    for x in (0..700).step_by(9) {
        let at = pos2(x as f32, end.center().y);
        if h.query_all_by_role(Role::Link).any(|l| l.rect().expand(2.).contains(at)) { continue; }
        h.drag_at(at);
        h.step();
        h.drop_at(at);
        h.step();
    }
    assert!(opened().is_empty(), "a click beside the links opened something");
    // Keyboard.
    h.get_by_role_and_label(Role::Link, "the guide").focus();
    h.step();
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert_eq!(opened(), ["https://a.example/x"]);
}

#[test]
fn a_link_is_where_its_words_are_in_every_script() {
    let words = ["guide", "الدليل", "المرجع", "案内"];
    let text = format!("ورابط [{}](https://a.example/1) و [{}](https://a.example/2) في الجملة [{}](https://a.example/3) **[{}](https://a.example/4)** end", words[1], words[2], words[3], words[0]);
    for (width, line, size) in [(900., Some(29.), 20.), (900., None, 14.), (150., Some(29.), 20.), (150., None, 14.)] {
        let inline = markdown::inline(&text);
        let mut h = Harness::builder().with_context_setup(crate::theme::install).build_ui(|ui| {
            let mut job = Style { size, line, ink: Color32::BLACK, bold: false }.job(ui, &inline);
            job.wrap.max_width = width;
            let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
            let places = places(&galley, inline.links.len());
            for (link, parts) in inline.links.iter().zip(&places) {
                let mut found = String::new();
                for (row, glyph) in galley.rows.iter().flat_map(|row| row.glyphs.iter().map(move |g| (row, g))).filter(|(_, g)| g.advance_width > 0.) {
                    let at = pos2(row.pos.x + glyph.pos.x + glyph.advance_width / 2., row.rect().center().y);
                    if parts.iter().any(|part| part.contains(at)) { found.push(glyph.chr); }
                }
                assert!(!found.is_empty(), "{} has no place at {width}", link.label);
                assert!(found.chars().all(|c| link.label.contains(c)), "{} is drawn at {found:?}", link.label);
            }
        });
        h.run_steps(2);
    }
}

#[test]
fn a_long_list_is_drawn_only_where_it_is_in_view() {
    let text = (0..600).map(|n| format!("- Item {n}\n")).collect::<String>();
    let mut h = window(&text, 700., 500.);
    h.run_steps(20);
    DRAWN.set(0);
    h.step();
    assert!((5..80).contains(&DRAWN.get()), "{} of 600 items were drawn", DRAWN.get());
    let top = |h: &Harness<'_, String>| h.query_by_label_contains("Item 599").unwrap().rect().bottom() - h.query_by_label_contains("Item 0").unwrap().rect().top();
    let before = top(&h);
    h.query_by_label_contains("Item 599").unwrap().scroll_to_me();
    h.run_steps(60);
    assert!((top(&h) - before).abs() <= 1., "the list changed its length");
}

#[test]
fn a_selection_reaches_across_paragraphs_lists_tables_and_code() {
    let mut h = window("First paragraph\n\n1. Numbered item\n\n| Head | Two |\n|---|---|\n| Cell | Three |\n\n```rust\nlet code = 1;\n```\n\nLast paragraph", 700., 600.);
    let from = h.get_by_label("First paragraph").rect().left_center() + vec2(1., 0.);
    let to = h.get_by_label("Last paragraph").rect().right_center() - vec2(1., 0.);
    select(&mut h, from, to);
    h.input_mut().events.push(egui::Event::Copy);
    h.step();
    let text = copied(&h).expect("nothing was copied");
    let mut at = 0;
    for part in ["First paragraph", "1. Numbered item", "Head", "Two", "Cell", "Three", "let code = 1;", "Last paragraph"] {
        at += text[at..].find(part).unwrap_or_else(|| panic!("{part} is missing or out of order in {text:?}"));
    }
}

#[test]
fn code_has_its_language_and_copies_exactly() {
    crate::language::set_current(crate::language::Words::new("en"));
    let code = "fn main() {\n    println!(\"hi\");\n}";
    let mut h = window(&format!("```rust\n{code}\n```"), 500., 300.);
    assert!(h.query_by_label("rust").is_some());
    h.get_by_label("Copy code").click();
    h.step();
    let mut text = copied(&h);
    if text.is_none() { h.step(); text = copied(&h); }
    assert_eq!(text.as_deref(), Some(code));
    h.step();
    assert!(h.query_by_label("Copied").is_some());
}

#[test]
fn long_code_and_wide_tables_scroll_sideways_in_a_narrow_window() {
    let wide = "wide ".repeat(60);
    let columns = "| A long heading ".repeat(9);
    let text = format!("Some{}\n\n```\n{wide}END\n```\n\n{columns}|\n{}|\n{columns}|", "long".repeat(80), "|---".repeat(9));
    let mut h = window(&text, 320., 900.);
    for shape in &h.output().shapes {
        let egui::Shape::Text(t) = &shape.shape else { continue };
        let seen = t.visual_bounding_rect().intersect(shape.clip_rect);
        assert!(!seen.is_positive() || seen.right() <= 320., "text runs out of the window: {:?}", t.galley.text());
    }
    let code = |h: &Harness<'_, String>| h.get_by_label_contains("END").rect();
    let before = code(&h);
    h.hover_at(pos2(160., before.center().y));
    h.step();
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point, delta: vec2(-300., 0.), phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(40);
    assert!(code(&h).left() < before.left() - 200., "the code did not scroll sideways");
}

/// Drags the pointer with the button held.
fn select<S>(h: &mut Harness<'_, S>, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.step();
    h.drag_at(from);
    h.step();
    for n in 1..=12 {
        h.hover_at(from + (to - from) * (n as f32 / 12.));
        h.step();
    }
    h.drop_at(to);
    h.step();
}

#[test]
fn parts_of_long_code_hold_all_of_it() {
    for code in [String::new(), "a".into(), "a\n".into(), "\n\n".into(), "line å\n".repeat(450), "line\n".repeat(400) + "\n\nend",
        "x".repeat(50_000) + "\n\n" + &"y".repeat(50_000) + "\n", "界\n".to_owned() + &"å".repeat(30_000)] {
        let Some(Block::Code { code: read, parts, .. }) = parse(&format!("```\n{code}\n```")).pop() else { panic!() };
        assert_eq!(read, code);
        assert_eq!(parts.all.iter().map(|part| &code[part.bytes.clone()]).collect::<String>(), code);
        if !code.is_empty() { assert_eq!(parts.all.iter().map(|part| part.lines).sum::<usize>(), code.split('\n').count()); }
        for part in &parts.all {
            assert!(part.bytes.len() <= PART || !code[part.bytes.clone()].trim_end().contains('\n'), "{:?}", part.bytes);
        }
        assert!(code.split('\n').any(|line| line == &code[parts.widest.clone()]));
    }
}

#[test]
fn long_code_is_laid_out_only_where_it_is_in_view() {
    let line = |n: usize| format!("let value_{n:05} = read_settings(path)?; // {n:05}\n");
    let code: String = (0..20_000).map(line).collect();
    let mut h = window(&format!("Before\n\n```rust\n{code}```\n\nAfter"), 700., 700.);
    LETTERS.set(0);
    h.step();
    let drawn = LETTERS.get();
    assert!(drawn > 0 && drawn < 1_000 * line(0).len(), "{drawn} letters of {} were laid out", code.len());
    // The end is where the length of the code says, also when it comes into view.
    let length = |h: &Harness<'_, String>| h.get_by_label("After").rect().top() - h.get_by_label("Before").rect().top();
    let before = length(&h);
    assert!(before > 20_000. * CODE_LINE);
    h.get_by_label("After").scroll_to_me();
    h.run_steps(60);
    assert!((length(&h) - before).abs() <= 1., "the code changed its length");
    let last = h.get_by_label_contains("value_19999").rect();
    let after = h.get_by_label("After").rect();
    assert!(last.bottom() < after.top() && after.top() - last.bottom() < 60., "the last lines are not above what follows: {last:?} {after:?}");
}

#[test]
fn a_selection_across_the_parts_of_long_code_copies_it_exactly() {
    let lines: Vec<_> = (0..650).map(|n| if n % 7 == 3 { String::new() } else { format!("line {n:03}") }).collect();
    let mut h = window(&format!("```\n{}\n```", lines.join("\n")), 700., 14_500.);
    let first = h.get_by_label_contains("line 000").rect();
    let row = |n: usize| first.top() + (n as f32 + 0.5) * CODE_LINE;
    // The first and the last line of this are in other parts than the middle.
    select(&mut h, pos2(first.left() + 1., row(190)), pos2(first.right() - 1., row(408)));
    h.input_mut().events.push(egui::Event::Copy);
    h.step();
    assert_eq!(copied(&h).as_deref(), Some(lines[190..=408].join("\n").as_str()));
}

#[test]
fn a_very_long_line_is_cut_on_screen_and_copied_whole() {
    crate::language::set_current(crate::language::Words::new("en"));
    let long = "x".repeat(200_000);
    let text = format!("Data {long} and more words\n\n```\nfirst\n{long}\nlast\n```\n\nAfter");
    let mut h = window(&text, 700., 700.);
    // High enough for all of it.
    h.set_size(vec2(700., 6_000.));
    h.run_steps(3);
    LETTERS.set(0);
    h.step();
    // One frame can be two passes.
    assert!(LETTERS.get() < 100_000, "{} letters were laid out", LETTERS.get());
    assert!(h.query_by_label_contains("… and more words").is_some(), "the text after the long line is gone");
    assert!(h.query_by_label_contains("last").is_some());
    h.get_by_label("Copy code").click();
    h.step();
    let mut code = copied(&h);
    if code.is_none() { h.step(); code = copied(&h); }
    assert!(code == Some(format!("first\n{long}\nlast")), "the copied code is not complete");
    // Text in any language keeps its words, and so does text of any length with spaces.
    for text in ["word ".repeat(9_000), "字".repeat(9_000)] { assert_eq!(shorten(&h.ctx, &text), text); }
}

#[test]
fn a_selection_that_passes_a_cut_text_copies_all_of_it() {
    crate::language::set_current(crate::language::Words::new("en"));
    // They begin with the same letters, so only their own ends tell them apart.
    let [data, line, own] = ["DATA", "LINE", "OWN"].map(|end| "x".repeat(60_000) + end);
    let text = format!("Data {data} and more words\n\n```\nfirst\n{line}\nlast\n```");
    let mut h = talk(vec![message(1, "lead", text), message(2, USER, format!("Mine {own} is here"))], 9_000.);
    let copy = |h: &mut Harness<'static, Vec<Message>>, from: Pos2, to: Pos2| {
        select(h, from, to);
        h.run_steps(2);
        h.input_mut().events.push(egui::Event::Copy);
        h.step();
        copied(h).expect("nothing was copied")
    };
    let inside = vec2(1., 5.);
    let prose = h.get_by_label_contains("and more words").rect();
    let (first, last) = (h.get_by_label("first").rect(), h.get_by_label("last").rect());
    let mine = h.get_by_label_contains("is here").rect();
    assert!(copy(&mut h, prose.min + inside, prose.max - inside) == format!("Data {data} and more words"));
    assert!(copy(&mut h, first.min + inside, last.min + vec2(200., 5.)) == format!("first\n{line}\nlast"));
    assert!(copy(&mut h, mine.min + inside, mine.max - inside) == format!("Mine {own} is here"));
    // A selection that ends before the cut has nothing of what was cut.
    let some = copy(&mut h, prose.min + inside, prose.min + vec2(200., 45.));
    assert!(some.starts_with("Data x") && some.len() < 1_000, "{} letters", some.len());
    // All that is selected of two different texts, in their order.
    let both = copy(&mut h, prose.min + inside, last.min + vec2(200., 5.));
    assert!(both.contains(&data) && both.contains(&line) && !both.contains(digit) && !both.contains('…'));
}

#[test]
fn a_screen_reader_does_not_get_the_signs_of_a_cut_text() {
    crate::language::set_current(crate::language::Words::new("en"));
    let mut h = window(&format!("Data {} and more words", "x".repeat(60_000)), 700., 700.);
    h.set_size(vec2(700., 6_000.));
    h.run_steps(3);
    let mut rows = String::new();
    for row in h.query_all_by_role(egui::accesskit::Role::TextRun) {
        rows += &egui_kittest::kittest::NodeT::accesskit_node(&row).value().unwrap_or_default();
    }
    assert!(rows.contains("words") && rows.contains('…') && !rows.contains(digit));

    let mut piece = egui::accesskit::Node::new(egui::accesskit::Role::TextRun);
    piece.set_value(format!("å{}…{} b\n", DIGITS[1], DIGITS[2]));
    piece.set_character_lengths([2, 3, 3, 3, 1, 1, 1]);
    clean(&mut piece);
    assert_eq!((piece.value(), piece.character_lengths()), (Some("å… b\n"), &[2, 0, 3, 0, 1, 1, 1][..]));
}

#[test]
fn a_selection_that_ends_at_a_cut_is_put_together_right() {
    let tag = |n: usize| String::from_iter([DIGITS[0], DIGITS[0], DIGITS[0], DIGITS[n]]);
    let cuts = Cuts(vec!["zero".into(), "one".into(), String::new()]);
    let (a, b, unknown) = (tag(0), tag(1), tag(2));
    for (selected, whole) in [
        ("plain … text".to_owned(), "plain … text"),
        (format!("x{a}…{a} y\nx{b}…{b}"), "xzero y\nxone"),
        (format!("x{a}…"), "xzero"),
        (format!("…{b} y"), "one y"),
        (format!("x{b}"), "x"),
        (format!("{b} y"), " y"),
        (format!("{}…{b} y", DIGITS[1]), "one y"),
        (format!("x{unknown}…{unknown} y"), "x… y"),
    ] {
        assert_eq!(cuts.whole(&selected), whole);
    }
}

#[test]
fn an_answer_is_read_once_and_only_the_part_in_view_is_drawn() {
    let text = (0..400).map(|n| format!("Paragraph {n} with **bold**\n\n- Item {n}\n\n")).collect::<String>() + "The last words";
    PARSED.set(0);
    let mut h = window(&text, 700., 500.);
    h.run_steps(20);
    assert_eq!(PARSED.get(), 1);
    DRAWN.set(0);
    h.step();
    let drawn = DRAWN.get();
    assert!(drawn > 5 && drawn < 80, "{drawn} of 800 blocks were drawn");
    assert!(h.query_by_label("The last words").is_some(), "a screen reader lost the end");
    // The length stays the same when the end is drawn.
    let length = |h: &Harness<'_, String>, end: &str| h.get_by_label(end).rect().top() - h.get_by_label("Paragraph 0 with bold").rect().top();
    let before = length(&h, "The last words");
    h.get_by_label("The last words").scroll_to_me();
    h.run_steps(60);
    assert!((length(&h, "The last words") - before).abs() <= 1., "the answer changed its length");
    // Text that is still being written is read again, and only then.
    h.state_mut().push_str(" and more");
    DRAWN.set(0);
    h.step();
    let drawn = DRAWN.get();
    // One frame can be two passes.
    assert!(drawn > 0 && drawn < 160, "{drawn} of 800 blocks were drawn for a few new words");
    h.run_steps(20);
    assert_eq!(PARSED.get(), 2);
    assert!(h.query_by_label("The last words and more").is_some());
}

#[test]
fn every_step_of_a_written_answer_can_be_drawn() {
    let mut h = window("", 360., 700.);
    for (at, _) in RICH.char_indices() {
        *h.state_mut() = RICH[..at].to_owned();
        h.step();
    }
    *h.state_mut() = RICH.to_owned();
    h.run_steps(2);
    for word in ["w14", "w17"] { assert!(h.query_by_label(word).is_some(), "{word}"); }
    assert!(h.query_by_role_and_label(Role::Link, "w9").is_some());
}

fn talk(rows: Vec<Message>, height: f32) -> Harness<'static, Vec<Message>> {
    crate::language::set_current(crate::language::Words::new("en"));
    let mut h = Harness::builder().with_size(vec2(720., height)).with_context_setup(crate::theme::install).build_ui_state(|ui, rows: &mut Vec<Message>| {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            crate::conv::transcript(ui, &rows.iter().collect::<Vec<_>>(), "Anton", "home", crate::language::Words::new("en"), &Default::default());
        });
    }, rows);
    h.run_steps(45);
    h
}

fn message(n: usize, from: &str, text: String) -> Message {
    let to = if from == USER { "lead" } else { USER };
    Message { id: format!("m{n}"), team_id: jarvis_core::assistant::ID.into(), from: from.into(), to: to.into(), text, created_at: 1_700_000_000_000 }
}

#[test]
fn copying_a_whole_message_keeps_the_markdown() {
    let mut h = talk(vec![message(1, "lead", RICH.into())], 900.);
    h.get_by_label("Copy").click();
    let mut text = None;
    for _ in 0..3 {
        h.step();
        text = text.or_else(|| h.output().platform_output.commands.iter().find_map(|c| match c { egui::OutputCommand::CopyText(t) => Some(t.clone()), _ => None }));
    }
    assert_eq!(text.as_deref(), Some(RICH));
}

/// What is copied after a drag from the first message, which is longer than the view, to below the
/// chat. The last message is marked with `state`. `change` runs before each frame of the drag.
fn copied_below(mut rows: Vec<Message>, state: State, change: impl Fn(usize, &mut Vec<Message>)) -> String {
    crate::language::set_current(crate::language::Words::new("en"));
    rows[0].text = (0..60).map(|n| format!("Paragraph number {n}.\n\n")).collect();
    let marked = rows.last().unwrap().id.clone();
    let mut h = Harness::builder().with_size(vec2(720., 520.)).with_context_setup(crate::theme::install).build_ui_state(move |ui, rows: &mut Vec<Message>| {
        crate::stream::mark_as(ui, &marked, state);
        egui::ScrollArea::vertical().max_height(380.).auto_shrink([false, false]).show(ui, |ui| {
            crate::conv::transcript(ui, &rows.iter().collect::<Vec<_>>(), "Anton", "home", crate::language::Words::new("en"), &Default::default());
            ui.label("Anton is writing");
        });
    }, rows);
    h.run_steps(45);
    let from = h.get_by_label("Paragraph number 1.").rect().left_center() + vec2(1., 0.);
    h.hover_at(from);
    h.step();
    h.drag_at(from);
    h.step();
    h.hover_at(from + vec2(40., 60.));
    h.step();
    let below = pos2(from.x + 40., 480.);
    h.hover_at(below);
    for n in 0..20 {
        change(n, h.state_mut());
        h.step();
    }
    h.drop_at(below);
    h.run_steps(3);
    h.input_mut().events.push(egui::Event::Copy);
    h.step();
    let text = copied(&h).expect("the selection was lost");
    assert!(text.starts_with("Paragraph number 1.\n") && text.contains("Paragraph number 4."), "{text:?}");
    text
}

#[test]
fn dragging_below_the_chat_keeps_the_selection_while_an_answer_is_written() {
    // Both an answer that grows and one that the owner has sent meanwhile are far out of view.
    let rows = vec![message(1, "lead", String::new()), message(2, "lead", "Being written.\n\n- One\n- Two".into())];
    let text = copied_below(rows, State::Writing, |n, rows| {
        if n % 5 == 0 { rows[1].text.push_str("\n- More"); }
        if n == 7 { rows.push(message(3, USER, "Sent from the phone".into())); }
    });
    for far in ["Being written", "One", "More", "Sent from", "Anton is writing"] { assert!(!text.contains(far), "{far} was selected out of view"); }
}

#[test]
fn dragging_below_a_stopped_answer_does_not_select_the_line_under_it() {
    let text = copied_below(vec![message(1, "lead", String::new())], State::Stopped, |_, _| {});
    assert!(!text.contains("Stopped."), "what is between the view and the line is missing: {text:?}");
}

#[test]
fn a_selection_only_keeps_what_it_has_passed() {
    let text = (0..400).map(|n| format!("Paragraph number {n}.\n\n")).collect();
    let mut h = talk(vec![message(1, "lead", text)], 420.);
    let from = h.get_by_label("Paragraph number 1.").rect().left_center() + vec2(1., 0.);
    h.hover_at(from);
    h.step();
    h.drag_at(from);
    h.step();
    for n in 1..=6 {
        h.hover_at(from + vec2(40., n as f32 * 15.));
        h.step();
    }
    h.drop_at(from + vec2(40., 90.));
    h.run_steps(3);
    let copied = |h: &mut Harness<'static, Vec<Message>>| {
        h.input_mut().events.push(egui::Event::Copy);
        h.step();
        h.output().platform_output.commands.iter().find_map(|c| match c { egui::OutputCommand::CopyText(t) => Some(t.clone()), _ => None })
            .expect("the selection was lost")
    };
    let before = copied(&mut h);
    assert!(before.starts_with("Paragraph number 1.\n") && before.contains("Paragraph number 2"), "{before:?}");
    DRAWN.set(0);
    h.step();
    assert!((1..150).contains(&DRAWN.get()), "{} blocks were drawn", DRAWN.get());
    // The wheel only turns what is under the pointer, and a drop takes the pointer away.
    h.hover_at(from);
    for _ in 0..12 {
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point, delta: vec2(0., -120.), phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(12);
    }
    assert!(h.get_by_label("Paragraph number 1.").rect().bottom() < -NEAR, "the selection is still near the view");
    assert_eq!(copied(&mut h), before, "scrolling changed what is selected");
    DRAWN.set(0);
    h.step();
    assert!((1..150).contains(&DRAWN.get()), "{} blocks were drawn after scrolling", DRAWN.get());
}

#[test]
fn a_selection_over_many_messages_survives_scrolling() {
    let mut h = talk((0..30).map(|n| message(n, if n % 3 == 1 { USER } else { "lead" }, format!("Message number {n}.\n\nMore in {n}."))).collect(), 420.);
    let from = h.get_by_label("Message number 0.").rect().left_center() + vec2(1., 0.);
    h.hover_at(from);
    h.step();
    h.drag_at(from);
    h.step();
    h.hover_at(from + vec2(40., 60.));
    h.step();
    for _ in 0..12 {
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point, delta: vec2(0., -120.), phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(12);
    }
    assert!(h.get_by_label("Message number 0.").rect().bottom() < -400., "the first message is still near the view");
    let end = pos2(from.x + 300., 210.);
    h.hover_at(end);
    h.run_steps(2);
    h.drop_at(end);
    h.step();
    h.input_mut().events.push(egui::Event::Copy);
    h.step();
    let text = h.output().platform_output.commands.iter().find_map(|c| match c { egui::OutputCommand::CopyText(t) => Some(t.clone()), _ => None })
        .expect("the selection was lost");
    let last = (0..30).rev().find(|n| text.contains(&format!("Message number {n}."))).unwrap();
    assert!(last >= 6, "only reached message {last}");
    for n in 0..last { assert!(text.contains(&format!("Message number {n}.")), "message {n} is missing from {text:?}"); }
}

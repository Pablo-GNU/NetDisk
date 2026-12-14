//! Headless layout checks of the panel (tiny-skia text shaping, no window): single-line
//! labels cut with "…", only the disk list scrolls, and the largest editor fits the smallest
//! window. Measured sizes are written down in the README ("Window size").

use crate::app::*;
use crate::ellipsis::{fit, one_line};
use crate::form::{Field, LETTERS, Method};
use crate::view::{DEFAULT_SIZE, MIN_SIZE, editor_id};
use iced::advanced::layout::{Layout, Limits};
use iced::advanced::text::{self, Paragraph};
use iced::advanced::widget::{Id, Operation, Tree, operation::Scrollable};
use iced::{Font, Pixels, Rectangle, Size, Vector};
use netdisk::locale::Language;
use netdisk::profile::Store;
use netdisk::remote::{Mount, MountError, Teardown};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use zeroize::Zeroizing;

type Para = <iced::Renderer as text::Renderer>::Paragraph;

fn renderer() -> iced::Renderer {
    iced::Renderer::new(Font::DEFAULT, Pixels(16.0))
}

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn never(
    _: netdisk::profile::Profile,
    _: Option<Zeroizing<String>>,
    _: Option<String>,
) -> Result<Box<dyn Mount>, MountError> {
    Err(MountError::Failed("never".into()))
}

struct Ends;
impl Mount for Ends {
    fn release(self: Box<Self>) -> Teardown {
        Teardown::Released
    }
}

fn disk(name: &str, letter: char, root: &str, auth: &str) -> String {
    let root = serde_json_escape(root);
    format!(
        r#"{{"name":"{}","letter":"{letter}","host":"10.0.0.1","port":22,"user":"dev","root":"{root}","auth":{auth}}}"#,
        serde_json_escape(name)
    )
}

/// Just enough JSON escaping for the synthetic text of these tests.
fn serde_json_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

fn app(profiles: &[String]) -> (App, Dir) {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "netdisk-layout-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("discos.json");
    if !profiles.is_empty() {
        fs::write(&file, format!("[{}]", profiles.join(","))).unwrap();
    }
    let mut app = App::new(Store::load(file).unwrap(), never);
    app.drives = || 0;
    app.publish_language = |_| {};
    (app, Dir(dir))
}

fn words(a: &mut App, lang: Language) {
    a.lang = lang;
}

const LANGS: [Language; 2] = [Language::English, Language::Spanish];

/// What a headless pass over `App::view()` saw.
#[derive(Default)]
struct Seen {
    editor: Option<Rectangle>,
    right: f32,
    scrollables: Vec<(Rectangle, Rectangle)>,
}

impl Operation for Seen {
    fn container(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        operate_on_children: &mut dyn FnMut(&mut dyn Operation),
    ) {
        self.right = self.right.max(bounds.x + bounds.width);
        if id == Some(&Id::from(editor_id())) {
            self.editor = Some(bounds);
        }
        operate_on_children(self);
    }

    fn scrollable(
        &mut self,
        _: &mut dyn Scrollable,
        _: Option<&Id>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        _: Vector,
    ) {
        self.scrollables.push((bounds, content_bounds));
    }
}

fn look(app: &App, size: Size) -> Seen {
    let renderer = renderer();
    let element = app.view();
    let mut tree = Tree::new(&element);
    let node = element
        .as_widget()
        .layout(&mut tree, &renderer, &Limits::new(Size::ZERO, size));
    let mut seen = Seen::default();
    element
        .as_widget()
        .operate(&mut tree, Layout::new(&node), &renderer, &mut seen);
    seen
}

/// The editor shows every control: its box is as tall as its content, which it is only
/// when the window leaves it that much room (a smaller box would clip the lower rows).
fn editor_fits(app: &App, size: Size) -> bool {
    let height = |size| look(app, size).editor.map(|e| e.height);
    match (height(size), height(Size::new(size.width, 4000.0))) {
        (Some(here), Some(whole)) => here >= whole - 0.5,
        _ => false,
    }
}

/// Smallest window height (whole pixels) at which the editor fits at this width.
fn needed_height(app: &App, width: f32) -> f32 {
    let (mut lo, mut hi) = (200.0_f32, 2400.0_f32);
    assert!(editor_fits(app, Size::new(width, hi)), "never fits");
    while hi - lo > 1.0 {
        let mid = ((lo + hi) / 2.0).floor();
        if editor_fits(app, Size::new(width, mid)) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    hi
}

// ---- single-line labels ----

#[test]
fn a_label_that_fits_is_kept_and_one_that_does_not_ends_in_an_ellipsis() {
    let font = Font::DEFAULT;
    let size = Pixels(13.0);
    let text = "dev@10.0.0.1:22/srv/projects/a-long-folder-name";
    let whole = Para::with_text(text::Text {
        content: text,
        bounds: Size::INFINITY,
        size,
        line_height: text::LineHeight::default(),
        font,
        horizontal_alignment: iced::alignment::Horizontal::Left,
        vertical_alignment: iced::alignment::Vertical::Top,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::None,
    })
    .min_width();
    assert_eq!(fit::<Para>(text, whole + 1.0, size, font), text);
    let cut = fit::<Para>(text, whole / 2.0, size, font);
    assert!(cut.ends_with('…') && cut.chars().count() < text.chars().count());
    assert!(text.starts_with(cut.trim_end_matches('…')));
    // Whatever the room, the result is valid text and never longer than the original.
    for room in [0.0, 1.0, 5.0, 40.0, whole - 1.0] {
        let r = fit::<Para>(text, room, size, font);
        assert!(r.chars().count() <= text.chars().count() + 1);
    }
}

#[test]
fn a_cut_label_never_splits_a_character_and_newlines_become_spaces() {
    let (font, size) = (Font::DEFAULT, Pixels(13.0));
    let text =
        "año/日本語のフォルダ/😀😀😀/é\u{301}é\u{301}é\u{301}/línea\nsegunda\tcolumna/\u{202e}x";
    for room in (0..40).map(|n| n as f32 * 8.0) {
        let r = fit::<Para>(text, room, size, font);
        assert!(!r.contains('\n') && !r.contains('\t'));
    }
    assert_eq!(one_line("a\nb\r\nc\td"), "a b  c d");
    assert_eq!(one_line("日本語"), "日本語");
}

#[test]
fn a_long_connection_label_keeps_every_card_one_line_and_the_data_intact() {
    let long_root = format!("/{}", "carpeta-muy-larga/".repeat(30));
    let odd_root = "/línea\nsegunda/日本語/😀".to_owned();
    for lang in LANGS {
        let short = disk("Short", 'P', "/d", r#""Ask""#);
        let (mut a, _d) = app(std::slice::from_ref(&short));
        words(&mut a, lang);
        let base = look(&a, MIN_SIZE).scrollables[0].1.height;
        for root in [long_root.as_str(), odd_root.as_str()] {
            let json = disk(&"N".repeat(200), 'P', root, r#""Ask""#);
            let (mut b, _d) = app(&[json]);
            words(&mut b, lang);
            let seen = look(&b, MIN_SIZE);
            assert_eq!(
                seen.scrollables[0].1.height, base,
                "one disk is one card height, {lang:?}"
            );
            assert_eq!(b.store.profiles()[0].root, root, "stored data is untouched");
        }
    }
}

// ---- scrolling ----

#[test]
fn only_the_disk_list_scrolls() {
    let many: Vec<String> = LETTERS
        .chars()
        .skip(1) // Leave one letter available for Create.
        .map(|letter| disk(&format!("Disk {letter}"), letter, "/d", r#""Ask""#))
        .collect();
    let (mut a, _d) = app(&many);
    let seen = look(&a, MIN_SIZE);
    assert_eq!(seen.scrollables.len(), 1, "the list, and nothing else");
    let (bounds, content) = seen.scrollables[0];
    assert!(
        seen.editor.is_none(),
        "start on the list, without an editor"
    );
    assert!(
        content.height > bounds.height,
        "the disks overflow the list"
    );
    assert!(bounds.width >= MIN_SIZE.width - 48.0, "full-width list");
    for message in [Message::Edit(0), Message::Create] {
        let _ = a.update(message);
        let seen = look(&a, MIN_SIZE);
        assert_eq!(seen.scrollables, [(bounds, content)], "list stays put");
        let editor = seen.editor.expect("form over the list");
        assert!(editor.intersects(&bounds));
        assert!((editor.center_x() - MIN_SIZE.width / 2.0).abs() <= 0.5);
        assert!((editor.center_y() - MIN_SIZE.height / 2.0).abs() <= 0.5);
        assert!(editor_fits(&a, MIN_SIZE));
        let _ = a.update(Message::Close);
        assert!(look(&a, MIN_SIZE).editor.is_none(), "no placeholder");
    }

    // The licenses window is the other place to read at length, and stays scrollable.
    let _ = a.update(Message::Licenses);
    assert_eq!(look(&a, MIN_SIZE).scrollables.len(), 2);

    // No disks: neither the first-run button nor the first form scrolls.
    let (mut z, _d) = app(&[]);
    assert!(look(&z, MIN_SIZE).scrollables.is_empty());
    let _ = z.update(Message::Create);
    let seen = look(&z, MIN_SIZE);
    assert!(seen.scrollables.is_empty() && seen.editor.is_some());
}

#[test]
fn a_prompt_or_licenses_takes_priority_without_losing_the_draft() {
    let (mut a, _d) = app(&[disk("Disk", 'D', "/srv", r#""Ask""#)]);
    let _ = a.update(Message::Edit(0));
    let _ = a.update(Message::Text(Field::Name, "Draft".into()));
    for message in [Message::Toggle(0), Message::Licenses] {
        let _ = a.update(message);
        assert!(look(&a, MIN_SIZE).editor.is_none(), "only the top modal");
        let _ = a.update(Message::Escape);
        assert!(look(&a, MIN_SIZE).editor.is_some());
        assert!(matches!(&a.panel, Panel::Edit { form, .. } if form.name == "Draft"));
    }
    let _ = a.update(Message::Close);
    assert_eq!(a.store.profiles()[0].name, "Disk");
}

// ---- the largest form ----

/// Every editor state worth comparing, named for the report.
fn variants(lang: Language) -> Vec<(&'static str, App, Dir)> {
    let mut out = Vec::new();
    let mut add = |name: &'static str, profiles: Vec<String>, setup: &dyn Fn(&mut App)| {
        let (mut a, d) = app(&profiles);
        words(&mut a, lang);
        if !profiles.is_empty() {
            let _ = a.update(Message::Edit(0));
        }
        setup(&mut a);
        out.push((name, a, d));
    };
    let ask = || disk("Ask", 'D', "/srv", r#""Ask""#);
    let saved = || disk("Saved", 'D', "/srv", r#"{"Saved":"1"}"#);
    let key = || disk("Key", 'D', "/srv", r#"{"Key":"C:\\Demo\\sample\\key"}"#);
    let blame = |a: &mut App, text: &str| {
        if let Panel::Edit { error, .. } = &mut a.panel {
            *error = Some(text.to_owned());
        }
    };
    // The longest message the profile check can put in the editor.
    let longest = lang.pick(
        "Enter an absolute remote folder, for example /data.",
        "Indica una carpeta remota absoluta, por ejemplo /datos.",
    );
    let method = |a: &mut App, m: Method, save: bool| {
        if let Panel::Edit { form, .. } = &mut a.panel {
            form.method = m;
            form.save = save;
        }
    };
    let mount = |a: &mut App| {
        let _ = a.update(Message::Toggle(0));
        if a.prompt.is_some() {
            let _ = a.update(Message::PromptSubmit);
        }
        let _ = a.update(Message::Finished(
            0,
            Outcome::Mounted(Guard::new(Box::new(Ends))),
        ));
        let _ = a.update(Message::Edit(0));
    };
    add("create, ask", vec![], &|a| {
        let _ = a.update(Message::Create);
    });
    add("create, saved password", vec![], &|a| {
        let _ = a.update(Message::Create);
        method(a, Method::Password, true);
    });
    add("create, key", vec![], &|a| {
        let _ = a.update(Message::Create);
        method(a, Method::Key, false);
        if let Panel::Edit { form, .. } = &mut a.panel {
            form.keyfile = Some(PathBuf::from(r"C:\Demo\sample\key"));
        }
    });
    add("create, key, error", vec![], &|a| {
        let _ = a.update(Message::Create);
        method(a, Method::Key, false);
        blame(a, longest);
    });
    add("create, saved password, error", vec![], &|a| {
        let _ = a.update(Message::Create);
        method(a, Method::Password, true);
        blame(a, longest);
    });
    add("edit, ask", vec![ask()], &|_| {});
    add("edit, saved (password on file)", vec![saved()], &|_| {});
    add("edit, key", vec![key()], &|_| {});
    add("edit, saved, error", vec![saved()], &|a| blame(a, longest));
    add("edit, key, occupied letter", vec![key()], &|a| {
        a.drives = || 1 << 3;
    });
    add("edit, key, mounted", vec![key()], &|a| mount(a));
    add("edit, key, mounted + error", vec![key()], &|a| {
        mount(a);
        blame(a, longest);
    });
    // Preferred D: is held by another drive, so the disk is mounted on another letter just
    // this once: the editor shows "mounted" and "D: occupied" together.
    let moved = |a: &mut App| {
        a.drives = || 1 << 3;
        let _ = a.update(Message::Toggle(0));
        let _ = a.update(Message::ConflictAuto);
        if a.prompt.is_some() {
            let _ = a.update(Message::PromptInput(Secret::new("synthetic")));
            let _ = a.update(Message::PromptSubmit);
        }
        let _ = a.update(Message::Finished(
            0,
            Outcome::Mounted(Guard::new(Box::new(Ends))),
        ));
        let _ = a.update(Message::Edit(0));
    };
    let io = "The remote server closed the connection while the disk was being saved, so nothing was changed. Check C:\\Demo\\sample\\key and the network, then try again.";
    add(
        "edit, saved, mounted on another letter + D occupied",
        vec![saved()],
        &|a| moved(a),
    );
    add(
        "edit, saved, mounted + D occupied + error",
        vec![saved()],
        &|a| {
            moved(a);
            blame(a, longest);
        },
    );
    add(
        "edit, ask, mounted + D occupied + long IO error",
        vec![ask()],
        &|a| {
            moved(a);
            blame(a, io);
        },
    );
    add(
        "edit, saved, mounted + D occupied + long IO error",
        vec![saved()],
        &|a| {
            moved(a);
            blame(a, io);
        },
    );
    add(
        "edit, key, mounted + D occupied + long IO error",
        vec![key()],
        &|a| {
            moved(a);
            blame(a, io);
        },
    );
    add("edit, key, occupied letter + error", vec![key()], &|a| {
        a.drives = || 1 << 3;
        blame(a, longest);
    });
    add("edit, saved, mounted + error", vec![saved()], &|a| {
        mount(a);
        blame(a, longest);
    });
    add(
        "edit, saved, occupied letter + error",
        vec![saved()],
        &|a| {
            a.drives = || 1 << 3;
            blame(a, longest);
        },
    );
    out
}

#[test]
fn the_largest_form_fits_the_minimum_window_in_both_languages() {
    let mut worst = (0.0_f32, String::new());
    for lang in LANGS {
        for (name, a, _d) in variants(lang) {
            if name.contains("mounted") {
                assert!(
                    matches!(a.slots[0], Slot::Mounted { .. }),
                    "{name}: mounted"
                );
            }
            if name.contains("D occupied") {
                assert!(
                    a.slots[0].claimed_letter().is_some_and(|l| l != 'D'),
                    "{name}: mounted on another letter"
                );
                assert!(a.unavailable_preferred() == Some('D'), "{name}: D occupied");
            } else if name.contains("occupied") {
                assert!(a.unavailable_preferred().is_some(), "{name}: notice shown");
            }
            let need = needed_height(&a, MIN_SIZE.width);
            println!(
                "{lang:?} · {name}: window height needed at {}px wide = {need}",
                MIN_SIZE.width
            );
            if need > worst.0 {
                worst = (need, format!("{lang:?} · {name}"));
            }
        }
    }
    println!("largest: {} -> {}px", worst.1, worst.0);
    assert!(
        worst.0 <= MIN_SIZE.height,
        "the largest form ({}) needs {}px but the minimum is {}px",
        worst.1,
        worst.0,
        MIN_SIZE.height
    );
    // The minimum is the largest form plus a small margin, not a guess.
    assert!(
        MIN_SIZE.height - worst.0 <= 16.0,
        "minimum height {} is more than needed ({} for {})",
        MIN_SIZE.height,
        worst.0,
        worst.1
    );
    assert!(DEFAULT_SIZE.width >= MIN_SIZE.width && DEFAULT_SIZE.height >= MIN_SIZE.height);
}

#[test]
fn a_long_notice_cannot_take_height_from_the_editor() {
    let long = "x ".repeat(400);
    let json = disk("Disk", 'D', "/srv", r#""Ask""#);
    for lang in LANGS {
        let (mut a, _d) = app(&[json.clone()]);
        words(&mut a, lang);
        let _ = a.update(Message::Edit(0));
        a.notice = Some(Notice {
            text: long.clone(),
            error: false,
        });
        assert!(
            editor_fits(&a, MIN_SIZE),
            "{lang:?} with a notice in the disk list"
        );
        let (mut z, _d) = app(&[]);
        words(&mut z, lang);
        let _ = z.update(Message::Create);
        z.notice = Some(Notice {
            text: long.clone(),
            error: false,
        });
        assert!(
            editor_fits(&z, MIN_SIZE),
            "{lang:?} with a notice and no disks"
        );
    }
}

#[test]
fn header_and_status_fit_the_minimum_width_in_both_languages() {
    let json = disk("Disk", 'D', "/srv", r#""Ask""#);
    for lang in LANGS {
        let (mut a, _d) = app(&[json.clone()]);
        words(&mut a, lang);
        let seen = look(&a, MIN_SIZE);
        let wide = look(&a, Size::new(1200.0, MIN_SIZE.height));
        assert_eq!(
            seen.scrollables[0].0.height, wide.scrollables[0].0.height,
            "{lang:?}: header and status must not wrap"
        );
        assert!(
            seen.right <= MIN_SIZE.width + 0.5,
            "{lang:?}: {} wide",
            seen.right
        );
    }
}

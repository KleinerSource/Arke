//! GPUI tests: the sidebar and the Home page.

use super::*;

#[gpui::test]
fn pin_folders_favorites_and_expand_the_tree(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\p", vec![dir("a"), dir("b"), file("f.txt", 1)]);
    fs.insert_dir(
        r"C:\p\b",
        vec![dir("y"), dir("x"), dir("Z"), file("g.txt", 1)],
    );
    fs.insert_dir(r"C:\p\b\x", vec![dir("deep")]);
    fs.insert_many(r"C:\p\a", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\p");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\p"));
    wait_until(cx, &view, "sidebar", |v| !v.places.is_empty());
    let b = PathBuf::from(r"C:\p\b");

    // Folder context menu: add to the sidebar's favorites.
    right_click(&view, cx, Some(1));
    let labels = menu_labels(&view, cx).expect("menu should be open");
    assert!(
        labels.contains(&t!("sidebar.add_favorite").into_owned()),
        "{labels:?}"
    );
    run_command(&view, cx, MenuCommand::TogglePin);
    // One entry: goes to a free tile (one after the default Desktop), not the list.
    assert_eq!(
        labels
            .iter()
            .filter(|l| l.to_lowercase().contains("favorite"))
            .count(),
        1,
        "a single \"Add to favorites\" item: {labels:?}"
    );
    assert_eq!(
        settings(cx).favorites,
        Some(vec![PathBuf::from(r"C:\home\Desktop"), b.clone()])
    );
    assert!(settings(cx).pinned.is_empty());
    // Already a favorite: the menu shows "Remove from favorites", which takes it off the tiles.
    right_click(&view, cx, Some(1));
    let labels = menu_labels(&view, cx).unwrap();
    assert!(
        labels.contains(&t!("sidebar.remove_favorite").into_owned()),
        "{labels:?}"
    );
    run_command(&view, cx, MenuCommand::TogglePin);
    assert_eq!(
        settings(cx).favorites,
        Some(vec![PathBuf::from(r"C:\home\Desktop")])
    );

    // Tree: expanding b lists subfolders (no files) in the background, in case-insensitive natural
    // order. Folders without subfolders are detected up front (no expand chevron).
    // Pinned to the list, b's row has a chevron to click.
    let pin = b.clone();
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx)
            .update(cx, |s, cx| s.update(move |st| st.pinned = vec![pin], cx));
    });
    let chevron: &'static str = format!("fchev-0-{}", b.display()).leak();
    let deadline = Instant::now() + Duration::from_secs(20);
    while cx.debug_bounds(chevron).is_none() {
        assert!(Instant::now() < deadline, "{chevron} never drawn");
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    click_drawn(cx, chevron);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if let Some(children) = ws.update(cx, |ws, cx| {
            ws.sidebar().read(cx).tree().children(&b).cloned().flatten()
        }) {
            assert_eq!(*children, [b.join("x"), b.join("y"), b.join("Z")]);
            ws.update(cx, |ws, cx| {
                assert!(
                    !ws.sidebar().read(cx).tree().is_leaf(&b.join("x")),
                    "x has subfolders"
                );
                assert!(ws.sidebar().read(cx).tree().is_leaf(&b.join("y")));
                assert!(ws.sidebar().read(cx).tree().is_leaf(&b.join("Z")));
            });
            break;
        }
        assert!(Instant::now() < deadline, "subfolders not listed");
        std::thread::sleep(Duration::from_millis(5));
    }

    // Entering a folder records it in Recent (for Ctrl+T).
    view.update(cx, |v, cx| {
        v.navigate(PathBuf::from(r"C:\p\a"), NavKind::New, cx);
    });
    wait_until(cx, &view, "load", loaded(r"C:\p\a"));
    assert_eq!(settings(cx).recent.first(), Some(&PathBuf::from(r"C:\p\a")));
}

/// Home lists only the ten most recent files, newest first, even if the shell returns more.
#[gpui::test]
fn home_lists_the_ten_most_recent_files(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let now = SystemTime::now();
    *shell.recent.lock() = (0..15)
        .map(|i| crate::home::RecentFile {
            path: PathBuf::from(format!(r"C:\docs\file{i}.txt")),
            used: now - Duration::from_secs(60 * i),
        })
        .collect();
    let (_ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\t");
    // Tall enough that every row is on the page.
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(1600.)));
    screen::connect(cx);
    open_home(cx, false);
    // The recent files as Home lists them, by name ("file0.txt, docs": name, folder).
    let rows = |cx: &mut VisualTestContext| -> Vec<String> {
        screen::Screen::read(cx)
            .in_order()
            .into_iter()
            .filter(|n| n.role() == "Button" && n.element().contains("\"home-recent\""))
            .map(|n| n.label().split(", ").next().unwrap_or_default().to_owned())
            .collect()
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    let listed = loop {
        let listed = rows(cx);
        if !listed.is_empty() {
            break listed;
        }
        assert!(Instant::now() < deadline, "recent files never loaded");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(*shell.recent_limit.lock(), Some(crate::home::RECENT_MAX));
    assert_eq!(listed.len(), 10, "{listed:?}");
    assert_eq!(listed[0], "file0.txt");
    assert_eq!(listed[9], "file9.txt");
}

/// #330: a drive plugged in while Arke runs shows in the sidebar of every window right away,
/// not only after a restart, and goes away when pulled out.
#[gpui::test]
fn a_drive_plugged_in_shows_in_the_sidebar(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\d", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\d");
    cx.run_until_parked();
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    let has_usb = |v: &Explorer| v.places.iter().any(|p| p.path == Path::new(r"E:\"));
    assert!(!view.update(cx, |v, _| has_usb(v)));

    shell.extra_places.lock().push(Place {
        label: "USB Drive (E:)".into(),
        path: PathBuf::from(r"E:\"),
        kind: PlaceKind::Drive {
            remote: false,
            space: None,
        },
    });
    cx.cx.update(crate::workspace::reload_places_everywhere);
    wait_until(cx, &view, "the new drive", has_usb);

    shell.extra_places.lock().clear();
    cx.cx.update(crate::workspace::reload_places_everywhere);
    wait_until(cx, &view, "the drive gone", |v| !has_usb(v));
}

#[gpui::test]
fn network_drives_and_shares_show_usage_on_home_and_sidebar(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    shell.extra_places.lock().extend([
        Place {
            label: r"media (\\nas) (Z:)".into(),
            path: PathBuf::from(r"Z:\"),
            kind: PlaceKind::Drive {
                remote: true,
                space: None,
            },
        },
        Place {
            label: r"offline (\\nas) (Y:)".into(),
            path: PathBuf::from(r"Y:\"),
            kind: PlaceKind::Drive {
                remote: true,
                space: None,
            },
        },
    ]);
    let z_space = (40u64 << 30, 100u64 << 30);
    let unc_space = (120u64 << 30, 500u64 << 30);
    shell.disk_free.lock().extend([
        (PathBuf::from(r"Z:\"), z_space),
        (PathBuf::from(r"\\nas\docs"), unc_space),
    ]);
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\t");
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(1200.)));
    screen::connect(cx);
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(|st| st.net_places = vec![PathBuf::from(r"\\nas\docs")], cx);
        });
    });
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "network spaces loaded", |v| {
        loaded(r"C:\t")(v)
            && v.places.iter().any(|p| {
                p.path == Path::new(r"Z:\")
                    && p.kind
                        == PlaceKind::Drive {
                            remote: true,
                            space: Some(z_space),
                        }
            })
            && v.share_space(Path::new(r"\\nas\docs")) == Some(unc_space)
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();

    let z_text = t!(
        "home.space",
        free = arke_core::format::format_size(z_space.0),
        total = arke_core::format::format_size(z_space.1)
    )
    .into_owned();
    let unc_text = t!(
        "home.space",
        free = arke_core::format::format_size(unc_space.0),
        total = arke_core::format::format_size(unc_space.1)
    )
    .into_owned();

    // Path bar root popup shows usage for both the mapped network drive and the UNC share.
    let lead = cx
        .debug_bounds("crumb-roots")
        .expect("crumb-roots is drawn");
    cx.simulate_click(lead.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    let popup_rows = view
        .update(cx, |v, _| v.path_popup_rows_for_test())
        .unwrap();
    assert!(
        popup_rows
            .iter()
            .any(|(name, detail, _)| name.contains("Z:")
                && detail.as_deref() == Some(z_text.as_str())),
        "{popup_rows:?}"
    );
    assert!(
        popup_rows
            .iter()
            .any(|(name, detail, _)| name.contains("docs")
                && detail.as_deref() == Some(unc_text.as_str())),
        "{popup_rows:?}"
    );
    assert!(
        popup_rows
            .iter()
            .any(|(name, detail, _)| name.contains("Y:") && detail.is_none()),
        "{popup_rows:?}"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    // Home shows usage for Z: and \\nas\docs, while offline Y: stays without usage text.
    open_home(cx, false);
    cx.run_until_parked();
    let labels: Vec<String> = screen::Screen::read(cx)
        .in_order()
        .into_iter()
        .filter(|n| n.role() == "Button")
        .map(|n| n.label().to_owned())
        .collect();
    assert!(
        labels
            .iter()
            .any(|l| l.contains("Z:") && l.contains(&z_text)),
        "{labels:?}"
    );
    assert!(
        labels
            .iter()
            .any(|l| l.contains(r"\\nas\docs") && l.contains(&unc_text)),
        "{labels:?}"
    );
    assert!(
        labels
            .iter()
            .any(|l| l.contains("Y:") && !l.contains(&z_text) && !l.contains(&unc_text)),
        "{labels:?}"
    );
    assert!(
        cx.debug_bounds("drive usage bar").is_some(),
        "sidebar renders usage bars for network drives"
    );
}

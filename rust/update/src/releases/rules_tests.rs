//! releases/rules.test.ts's cases.

use super::*;

const DIGEST: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn v(s: &str) -> Semver {
    parse_version(s).unwrap_or_else(|| panic!("{s} isn't a version"))
}

fn asset(name: &str, digest: Option<&str>) -> GhAsset {
    GhAsset {
        name: name.into(),
        browser_download_url: format!("http://x/download/{name}"),
        size: Some(42.0),
        digest: digest.map(str::to_owned),
    }
}

fn release(tag: &str, prerelease: bool) -> GhRelease {
    let version = tag.trim_start_matches('v');
    GhRelease {
        tag_name: tag.into(),
        draft: Some(false),
        prerelease: Some(prerelease),
        published_at: Some("2026-10-01T00:00:00Z".into()),
        body: Some(format!("notes for {version}")),
        html_url: Some(format!("https://github.com/o/r/releases/tag/{tag}")),
        assets: Some(vec![
            asset(
                &format!("huntaway-server-{version}-linux-x64.tar.gz"),
                Some(DIGEST),
            ),
            asset(
                &format!("huntaway-server-{version}-mac-arm64.tar.gz"),
                Some(DIGEST),
            ),
            asset(
                &format!("huntaway-{version}-linux-x64.pacman"),
                Some(DIGEST),
            ),
            asset(
                &format!("huntaway-{version}-linux-x86_64.AppImage"),
                Some(DIGEST),
            ),
            asset(&format!("huntaway-{version}-release.json"), Some(DIGEST)),
        ]),
    }
}

fn picked(releases: &[GhRelease], pre: bool, bad: &[&str]) -> Option<String> {
    let bad: Vec<String> = bad.iter().map(|b| (*b).to_owned()).collect();
    pick(releases, TS_PACKAGE, "linux-x64", pre, &bad).map(|p| version_string(&p.version))
}

fn state(f: impl FnOnce(&mut Installed)) -> Installed {
    let mut s = Installed::default();
    f(&mut s);
    s
}

fn some(s: &str) -> Option<String> {
    Some(s.to_owned())
}

#[test]
fn orders_as_semver_does() {
    let ordered = [
        "0.1.0",
        "0.2.0-alpha",
        "0.2.0-alpha.1",
        "0.2.0-alpha.beta",
        "0.2.0-beta.2",
        "0.2.0-beta.11",
        "0.2.0-rc.1",
        "0.2.0",
        "0.10.0",
        "1.0.0",
    ];
    for w in ordered.windows(2) {
        assert_eq!(
            compare(&v(w[0]), &v(w[1])),
            Ordering::Less,
            "{} < {}",
            w[0],
            w[1]
        );
    }
    for bad in ["1.2", "01.2.3", "v1.2.3", "1.2.3-", "release/v1"] {
        assert!(parse_version(bad).is_none(), "{bad}");
    }
    assert_eq!(version_string(&v("1.2.3-rc.1+b5")), "1.2.3-rc.1+b5");
}

#[test]
fn picks_the_highest_version_with_a_server_for_this_platform() {
    assert_eq!(
        picked(
            &[
                release("v0.1.0", false),
                release("0.10.0", false),
                release("v0.2.0", false)
            ],
            false,
            &[]
        ),
        some("0.10.0")
    );
}

#[test]
fn skips_drafts_tags_that_arent_semver_and_assets_without_a_digest() {
    let draft = GhRelease {
        draft: Some(true),
        ..release("v0.4.0", false)
    };
    let undigested = GhRelease {
        assets: Some(vec![asset("huntaway-server-0.3.0-linux-x64.tar.gz", None)]),
        ..release("v0.3.0", false)
    };
    let bad_digest = GhRelease {
        assets: Some(vec![asset(
            "huntaway-server-0.2.5-linux-x64.tar.gz",
            Some("md5:abc"),
        )]),
        ..release("v0.2.5", false)
    };
    let other_platform = GhRelease {
        tag_name: "v0.2.2".into(),
        draft: None,
        prerelease: None,
        published_at: None,
        body: None,
        html_url: None,
        assets: Some(vec![asset(
            "huntaway-server-0.2.2-mac-arm64.tar.gz",
            Some(DIGEST),
        )]),
    };
    let stray = GhRelease {
        tag_name: "release/v1".into(),
        assets: Some(vec![]),
        ..other_platform.clone()
    };
    assert_eq!(
        picked(
            &[
                draft,
                undigested,
                bad_digest,
                other_platform,
                stray.clone(),
                release("v0.2.0", false)
            ],
            false,
            &[]
        ),
        some("0.2.0")
    );
    assert_eq!(picked(&[stray], false, &[]), None);
}

#[test]
fn prereleases_count_only_when_the_setting_is_on() {
    let list = [release("v0.3.0-beta.1", true), release("v0.2.0", false)];
    assert_eq!(picked(&list, false, &[]), some("0.2.0"));
    assert_eq!(picked(&list, true, &[]), some("0.3.0-beta.1"));
}

#[test]
fn a_bad_version_isnt_offered() {
    let list = [release("v0.3.0", false), release("v0.2.0", false)];
    assert_eq!(picked(&list, false, &["0.3.0"]), some("0.2.0"));
    let o: Vec<String> = offered(&list, TS_PACKAGE, "linux-x64", false, &["0.3.0".into()])
        .iter()
        .map(|o| version_string(&o.version))
        .collect();
    assert_eq!(o, ["0.2.0"]);
}

/// `release(tag)` with its Rust package beside the TypeScript one, as the release workflow attaches both.
fn with_rust(r: GhRelease) -> GhRelease {
    let version = tag_version(&r.tag_name).to_owned();
    let mut assets = r.assets.clone().unwrap_or_default();
    for platform in ["linux-x64", "mac-arm64"] {
        assets.push(asset(
            &format!("huntaway-rs-server-{version}-{platform}.tar.gz"),
            Some(DIGEST),
        ));
    }
    GhRelease {
        assets: Some(assets),
        ..r
    }
}

fn picked_rust(releases: &[GhRelease], pre: bool) -> Option<(String, String)> {
    pick(releases, RUST_PACKAGE, "linux-x64", pre, &[])
        .map(|p| (version_string(&p.version), p.asset.name))
}

#[test]
fn a_rust_host_takes_the_rust_package_and_a_typescript_host_the_typescript_one() {
    let list = [with_rust(release("v0.2.0", false))];
    assert_eq!(
        picked_rust(&list, false),
        Some((
            "0.2.0".into(),
            "huntaway-rs-server-0.2.0-linux-x64.tar.gz".into()
        ))
    );
    assert_eq!(
        pick(&list, TS_PACKAGE, "linux-x64", false, &[]).map(|p| p.asset.name),
        some("huntaway-server-0.2.0-linux-x64.tar.gz")
    );
    assert_eq!(
        package_asset_name(RUST_PACKAGE, "1.2.3-rc.1", "mac-arm64"),
        "huntaway-rs-server-1.2.3-rc.1-mac-arm64.tar.gz"
    );
}

#[test]
fn a_rust_host_skips_releases_without_a_rust_package_for_it() {
    // 0.4.0 has only the TypeScript package, 0.3.5's Rust one has no digest, 0.3.2's is another platform's, and
    // 0.3.1 is a prerelease: 0.3.0 is the newest a Rust host can run, though a TypeScript host would take 0.4.0.
    let no_digest = GhRelease {
        assets: Some(vec![asset(
            "huntaway-rs-server-0.3.5-linux-x64.tar.gz",
            None,
        )]),
        ..release("v0.3.5", false)
    };
    let other_platform = GhRelease {
        assets: Some(vec![asset(
            "huntaway-rs-server-0.3.2-mac-arm64.tar.gz",
            Some(DIGEST),
        )]),
        ..release("v0.3.2", false)
    };
    let list = [
        release("v0.4.0", false),
        no_digest,
        other_platform,
        with_rust(release("v0.3.1", true)),
        with_rust(release("v0.3.0", false)),
        with_rust(release("v0.2.0", false)),
    ];
    assert_eq!(picked_rust(&list, false).map(|p| p.0), some("0.3.0"));
    assert_eq!(picked_rust(&list, true).map(|p| p.0), some("0.3.1"));
    assert_eq!(picked(&list, false, &[]), some("0.4.0"));
    // A release list with no Rust package at all offers a Rust host nothing.
    assert_eq!(picked_rust(&[release("v0.9.0", false)], true), None);
    // Nor does a TypeScript host take a release that has only the Rust package.
    let rust_only = GhRelease {
        assets: Some(vec![asset(
            "huntaway-rs-server-0.5.0-linux-x64.tar.gz",
            Some(DIGEST),
        )]),
        ..release("v0.5.0", false)
    };
    assert_eq!(
        pick(&[rust_only], TS_PACKAGE, "linux-x64", false, &[]),
        None
    );
}

#[test]
fn says_when_githubs_rate_limit_resets_and_only_for_the_rate_limit() {
    assert_eq!(
        rate_limit(403, Some("0"), Some("1793491200")),
        Some(some("2026-11-01T00:00:00Z"))
    );
    assert_eq!(rate_limit(429, Some("0"), None), Some(None));
    assert_eq!(rate_limit(403, Some("12"), None), None);
    assert_eq!(rate_limit(500, Some("0"), None), None);
    assert_eq!(status_text(500), "500 Internal Server Error");
}

fn desktop(
    version: Option<&'static str>,
    shell: Option<&'static str>,
    install: &'static str,
) -> Desktop<'static> {
    Desktop {
        version,
        shell,
        install: Some(install),
        platform: "linux-x64",
    }
}

fn latest(tag: &str, shell: Option<&str>) -> Latest {
    let r = release(tag, false);
    Latest {
        offer: Offer {
            version: v(tag.trim_start_matches('v')),
            asset: r.assets.as_ref().unwrap()[0].clone(),
            release: r,
        },
        manifest: shell.map(str::to_owned),
    }
}

#[test]
fn the_manifest_says_whether_the_shell_is_outdated() {
    let d = desktop(Some("0.1.0"), Some("shell-0.2.0"), "pacman");
    assert!(
        !shell_status(&d, Some(&latest("v0.2.0", Some("shell-0.2.0"))))
            .unwrap()
            .outdated
    );
    let newer = shell_status(&d, Some(&latest("v0.3.0", Some("shell-0.3.0")))).unwrap();
    assert_eq!(
        (
            newer.outdated,
            newer.package.unwrap().name,
            newer.install,
            newer.version
        ),
        (
            true,
            "huntaway-0.3.0-linux-x64.pacman".to_owned(),
            "pacman".to_owned(),
            some("0.1.0")
        )
    );
    assert!(
        !shell_status(&d, Some(&latest("v0.4.0", None)))
            .unwrap()
            .outdated
    );
}

#[test]
fn an_app_newer_than_the_latest_release_isnt_offered_its_package() {
    let l = latest("v0.2.0", Some("shell-0.2.0"));
    for (app, outdated) in [
        ("0.3.0-rc.1", false),
        ("0.2.0", false),
        ("0.2.0-rc.1", true),
        ("0.1.0", true),
        ("not a version", false),
    ] {
        let d = Desktop {
            version: Some(app),
            shell: Some("shell-0.3.0-rc.1"),
            install: Some("pacman"),
            platform: "linux-x64",
        };
        assert_eq!(
            shell_status(&d, Some(&l)).unwrap().outdated,
            outdated,
            "{app}"
        );
    }
    let d = desktop(None, Some("shell-0.3.0-rc.1"), "pacman");
    assert!(shell_status(&d, Some(&l)).unwrap().outdated);
}

#[test]
fn shell_reports_how_the_app_was_installed() {
    let l = latest("v0.2.0", Some("shell-0.2.0"));
    let s = shell_status(
        &desktop(
            Some("0.1.0"),
            Some("shell-0.2.0"),
            "appimage:/home/me/Huntaway.AppImage",
        ),
        Some(&l),
    )
    .unwrap();
    assert_eq!(
        (
            s.install.as_str(),
            s.path.as_deref(),
            s.package.unwrap().name.as_str()
        ),
        (
            "appimage",
            Some("/home/me/Huntaway.AppImage"),
            "huntaway-0.2.0-linux-x86_64.AppImage"
        )
    );
    assert_eq!(
        package_name("appimage", "0.2.0", "linux-arm64"),
        some("huntaway-0.2.0-linux-arm64.AppImage")
    );
    assert_eq!(
        package_name("pacman", "0.2.0", "linux-x64"),
        some("huntaway-0.2.0-linux-x64.pacman")
    );
    let mac = shell_status(
        &desktop(
            Some("0.1.0"),
            Some("shell-0.2.0"),
            "mac:/Applications/Huntaway.app",
        ),
        Some(&l),
    )
    .unwrap();
    assert_eq!((mac.install.as_str(), mac.package), ("mac", None));
    let none = Desktop {
        version: None,
        shell: None,
        install: None,
        platform: "linux-x64",
    };
    assert!(shell_status(&none, Some(&l)).is_none());
}

#[test]
fn entries_outside_the_folder_and_links_are_refused() {
    assert_eq!(
        check_entries("top/\ntop/huntaway\ntop/ui/index.html\n"),
        None
    );
    assert!(
        check_entries("top/huntaway\ntop/../evil\n")
            .unwrap()
            .contains("outside its folder")
    );
    assert!(
        check_entries("/etc/passwd\n")
            .unwrap()
            .contains("outside its folder")
    );
    assert!(
        check_entries("./x\n")
            .unwrap()
            .contains("outside its folder")
    );
    assert!(
        check_entries("a/x\nb/y\n")
            .unwrap()
            .contains("more than one top folder (a and b)")
    );
    assert_eq!(check_entries("").as_deref(), Some("it's empty"));
    assert_eq!(
        check_types(
            "drwxr-xr-x u/g 0 2026-01-01 00:00 top/\n-rwxr-xr-x u/g 5 2026-01-01 00:00 top/huntaway\n"
        ),
        None
    );
    assert!(
        check_types("lrwxrwxrwx u/g 0 2026-01-01 00:00 top/etc -> /etc\n")
            .unwrap()
            .contains("isn't a file or a folder")
    );
}

#[test]
fn the_smoke_test_wants_the_version_it_was_given() {
    assert!(prints_version("huntaway 0.2.0\n", "0.2.0"));
    assert!(prints_version("huntaway v0.2.0\n", "0.2.0"));
    assert!(!prints_version("huntaway 0.1.9\n", "0.2.0"));
}

#[test]
fn state_json_round_trips_with_unknown_keys() {
    let r: Map<String, Value> = serde_json::from_str(
        r#"{"current":"0.2.0","previous":null,"staged":"0.3.0","trying":7,"bad":["0.2.5",3],"launches":[1,2],"x":"y"}"#,
    )
    .unwrap();
    let s = Installed::from_record(&r);
    assert_eq!(
        (
            s.current.clone(),
            s.staged.clone(),
            s.trying.clone(),
            s.bad.clone()
        ),
        (some("0.2.0"), some("0.3.0"), None, vec!["0.2.5".to_owned()])
    );
    let back = Installed {
        trying: some("0.3.0"),
        ..s
    }
    .to_record();
    assert_eq!(
        Value::Object(back).to_string(),
        r#"{"current":"0.2.0","previous":null,"staged":"0.3.0","trying":"0.3.0","bad":["0.2.5"],"launches":[1,2],"x":"y"}"#
    );
    let keys: Vec<String> =
        Installed::from_record(&serde_json::from_str(r#"{"z":1,"a":2,"bad":[]}"#).unwrap())
            .to_record()
            .keys()
            .cloned()
            .collect();
    assert_eq!(
        keys,
        ["current", "previous", "staged", "trying", "bad", "a", "z"]
    );
}

#[test]
fn settling_keeps_current_previous_and_staged() {
    let before = state(|s| {
        s.current = some("0.1.0");
        s.previous = some("0.1.5");
        s.staged = some("0.2.0");
        s.trying = some("0.2.0");
        s.bad = vec!["0.0.9".into()];
    });
    let after = settled(&before, "0.2.0");
    assert_eq!(
        (
            after.current.clone(),
            after.previous.clone(),
            after.staged.clone(),
            after.trying.clone(),
            after.bad.clone()
        ),
        (
            some("0.2.0"),
            some("0.1.0"),
            None,
            None,
            vec!["0.0.9".to_owned()]
        )
    );
    let mut entries: Vec<(String, bool)> = ["0.1.0", "0.1.5", "0.2.0", "0.3.0", "0.4.0.partial"]
        .iter()
        .map(|n| ((*n).to_owned(), true))
        .collect();
    entries.extend(
        ["state.json", "state.json.123.tmp", "notes.txt"]
            .iter()
            .map(|n| ((*n).to_owned(), false)),
    );
    assert_eq!(
        to_prune(&entries, &after),
        ["0.1.5", "0.3.0", "0.4.0.partial", "state.json.123.tmp"]
    );
    let with = |staged: &str| Installed {
        staged: some(staged),
        ..after.clone()
    };
    assert_eq!(settled(&with("0.3.0"), "0.2.0").staged, some("0.3.0"));
    assert_eq!(settled(&with("0.1.5"), "0.2.0").staged, None);
    let bad = settled(
        &state(|s| {
            s.current = some("0.2.0");
            s.previous = some("0.1.5");
            s.staged = some("0.3.0");
            s.bad = vec!["0.3.0".into()];
        }),
        "0.2.0",
    );
    assert_eq!((bad.staged, bad.bad), (None, vec!["0.3.0".to_owned()]));
}

#[test]
fn a_server_started_again_picks_the_version_it_updated_to() {
    let has = |x: &str| x == "0.2.0" || x == "0.3.0";
    let choose = |s: &Installed, running: &str| choose_at_startup(s, &v(running), has);
    assert_eq!(choose(&Installed::default(), "0.1.0").1, None);
    let both = state(|s| {
        s.current = some("0.3.0");
        s.previous = some("0.2.0");
    });
    let (next, pick, failed) = choose(&both, "0.1.0");
    assert_eq!(
        (pick, next.trying, failed),
        (some("0.3.0"), some("0.3.0"), None)
    );
    assert_eq!(choose(&both, "0.3.0").1, None);
    assert_eq!(choose(&both, "0.4.0").1, None);
    let tried = Installed {
        trying: some("0.3.0"),
        ..both.clone()
    };
    let (next, pick, failed) = choose(&tried, "0.1.0");
    assert_eq!(
        (
            pick,
            failed,
            next.current.clone(),
            next.previous.clone(),
            next.trying.clone(),
            next.bad.clone()
        ),
        (
            some("0.2.0"),
            some("0.3.0"),
            some("0.2.0"),
            None,
            some("0.2.0"),
            vec!["0.3.0".to_owned()]
        )
    );
    let (again, pick, _) = choose(&next, "0.1.0");
    assert_eq!(
        (pick, again.trying, again.bad),
        (None, None, vec!["0.3.0".to_owned(), "0.2.0".to_owned()])
    );
    assert_eq!(
        choose(&state(|s| s.current = some("0.4.0")), "0.1.0").1,
        None
    );
}

#[test]
fn a_newer_packages_server_takes_over_from_the_versions_downloaded_before_it() {
    let s = superseded(
        &state(|s| {
            s.current = some("0.0.0-old");
            s.previous = some("0.0.0-a");
            s.bad = vec!["0.0.0-b".into()];
        }),
        &v("0.1.0"),
    );
    assert_eq!(
        (s.current, s.previous, s.bad),
        (None, None, vec!["0.0.0-b".to_owned()])
    );
    let kept = superseded(
        &state(|s| {
            s.current = some("0.2.0");
            s.previous = some("0.0.1");
        }),
        &v("0.1.0"),
    );
    assert_eq!((kept.current, kept.previous), (some("0.2.0"), None));
}

#[test]
fn rollback_and_putting_it_back_keep_what_a_download_staged_meanwhile() {
    let before = state(|s| {
        s.current = some("0.2.0");
        s.previous = some("0.1.5");
        s.staged = some("0.2.5");
        s.bad = vec!["0.0.9".into()];
    });
    let rolled = rolled_back(&before, "0.2.0", Some("0.1.5"));
    assert_eq!(
        (
            rolled.current.clone(),
            rolled.previous.clone(),
            rolled.bad.clone()
        ),
        (
            some("0.1.5"),
            None,
            vec!["0.0.9".to_owned(), "0.2.0".to_owned()]
        )
    );
    let back = not_rolled_back(
        &Installed {
            staged: some("0.3.0"),
            ..rolled
        },
        &before,
        "0.2.0",
        Some("0.1.5"),
    );
    assert_eq!(
        back.to_record(),
        Installed {
            staged: some("0.3.0"),
            ..before
        }
        .to_record()
    );
    let bundled = rolled_back(
        &state(|s| {
            s.current = some("0.2.0");
            s.trying = some("0.2.0");
        }),
        "0.2.0",
        None,
    );
    assert_eq!(
        (bundled.current, bundled.trying, bundled.bad),
        (None, None, vec!["0.2.0".to_owned()])
    );
}

#[test]
fn a_release_reports_the_commit_it_was_built_from() {
    use huntaway_platform::config::pick_commit;
    assert_eq!(
        pick_commit(Some("built"), Some("bundle"), false),
        some("built")
    );
    assert_eq!(
        pick_commit(Some("built"), Some("bundle"), true),
        some("built")
    );
    assert_eq!(pick_commit(None, Some("bundle"), false), some("bundle"));
    assert_eq!(
        pick_commit(Some(" "), Some(" bundle\n"), false),
        some("bundle")
    );
    assert_eq!(pick_commit(None, Some("bundle"), true), None);
    assert_eq!(pick_commit(None, Some(""), false), None);
}

use std::os::unix::fs::PermissionsExt;

use super::*;

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_more_than_two_images_decode_at_once() {
    let dir = scratch();
    let (busy, log) = (dir.join("busy"), dir.join("log"));
    fs::create_dir(&busy).unwrap();
    // Stands in for vipsthumbnail: notes how many copies are running.
    let vips = script(
        &dir,
        "vips",
        &format!(
            "mkdir {busy}/$$; ls {busy} | wc -l >> {log}; sleep 0.2; rmdir {busy}/$$\n\
             for arg; do out=$arg; done; echo x > \"${{out%%[*}}\"",
            busy = busy.display(),
            log = log.display()
        ),
    );
    let tools = std::sync::Arc::new(Tools {
        vipsthumbnail: vips,
        vipsheader: script(&dir, "header", "echo 100"),
    });

    let mut jobs = tokio::task::JoinSet::new();
    for i in 0..6 {
        let (tools, out) = (tools.clone(), dir.join(format!("out{i}")));
        fs::create_dir(&out).unwrap();
        jobs.spawn(async move { render(&tools, Path::new("in.jpg"), &out).await.map(|_| ()) });
    }
    while let Some(done) = jobs.join_next().await {
        done.unwrap().unwrap();
    }

    let seen: Vec<u32> = fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|line| line.trim().parse().unwrap())
        .collect();
    assert_eq!(seen.len(), 12);
    assert_eq!(seen.iter().max(), Some(&2), "{seen:?}");
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn the_job_directory_is_removed_after_an_error_or_a_panic() {
    let root = scratch();
    let tools = Tools {
        vipsthumbnail: script(&root, "fails", "echo broken >&2; exit 1"),
        ..Tools::default()
    };

    let work = root.join("ingest");
    let path;
    {
        let job = JobDir::create(&work).unwrap();
        path = job.path().to_owned();
        fs::write(path.join("input.jpg"), "data").unwrap();
        let error = render(&tools, &path.join("input.jpg"), &path).await;
        assert!(error.is_err_and(|message| message.contains("broken")));
    }
    assert!(!path.exists());

    let panicking = work.clone();
    let failed = tokio::spawn(async move {
        let _job = JobDir::create(&panicking).unwrap();
        panic!("mid-job");
    })
    .await;
    assert!(failed.is_err());
    assert_eq!(fs::read_dir(&work).unwrap().count(), 0);

    fs::create_dir_all(work.join("stale")).unwrap();
    fs::write(work.join("stale/file"), "x").unwrap();
    sweep(&work);
    assert_eq!(fs::read_dir(&work).unwrap().count(), 0);
    fs::remove_dir_all(root).unwrap();
}

/// Needs libvips-tools, as the server does.
#[tokio::test]
async fn real_libvips_resizes_without_enlarging() {
    let dir = scratch();
    for (name, width, height, thumb_width, ratio) in [
        ("big", 3000, 2000, 400, "3/2"),
        ("small", 200, 300, 200, "2/3"),
    ] {
        let input = dir.join(format!("{name}.jpg"));
        let mut make = Command::new("vips");
        make.args(["black"]).arg(&input);
        make.args([width.to_string(), height.to_string()]);
        run(make, TOOL_TIMEOUT).await.unwrap();

        let out = dir.join(name);
        fs::create_dir(&out).unwrap();
        let image = render(&Tools::default(), &input, &out).await.unwrap();

        assert_eq!(image.aspect_ratio, ratio);
        assert_eq!(&image.thumb[8..12], b"WEBP");
        let header = Path::new("vipsheader");
        let got = dimension(header, &out.join("thumb.webp"), "width").await;
        assert_eq!(got, Ok(thumb_width));
        let got = dimension(header, &out.join("display.webp"), "width").await;
        assert_eq!(got, Ok(width.min(1600)));
    }
    fs::remove_dir_all(dir).unwrap();
}

use std::{fs, os::unix::fs::PermissionsExt, path::Path};

use axum::{extract::Request, http::Method};

use super::*;
use crate::{auth::Auth, b2};

/// A B2 that accepts every upload and delete.
async fn fake_b2() -> (String, Arc<Mutex<Vec<String>>>) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let app = Router::<()>::new().fallback(move |request: Request| {
        let seen = seen.clone();
        async move {
            seen.lock()
                .unwrap()
                .push(format!("{} {}", request.method(), request.uri().path()));
            if request.method() == Method::DELETE {
                StatusCode::NO_CONTENT
            } else {
                axum::body::to_bytes(request.into_body(), 1 << 24)
                    .await
                    .unwrap();
                StatusCode::OK
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, log)
}

struct Setup {
    dir: PathBuf,
    state: AppState,
    drive: Arc<Drive>,
    uploads: Arc<Mutex<Vec<String>>>,
}

impl Setup {
    /// A stand-in rclone that lists `listing.json` and copies one real photo.
    async fn new() -> Self {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("photo.jpg");
        let mut make = Command::new("vips");
        make.arg("black").arg(&photo).args(["60", "80"]);
        ingest::run(make, Duration::from_secs(30)).await.unwrap();

        let rclone = dir.join("rclone");
        let script = format!(
            "#!/bin/sh\ncase \"$3\" in\n lsjson) cat {0}/listing.json ;;\n \
             copyto) case \"$4\" in *corrupt*) echo nope > \"$5\" ;; *) cp {0}/photo.jpg \"$5\" ;; esac ;;\nesac\n",
            dir.display()
        );
        fs::write(&rclone, script).unwrap();
        fs::set_permissions(&rclone, fs::Permissions::from_mode(0o755)).unwrap();

        let (url, uploads) = fake_b2().await;
        let mut state = AppState::for_test(Some(b2::test_client(&url)), Auth::disabled());
        let drive = Arc::new(Drive::new(
            rclone,
            dir.join("rclone.conf"),
            "Publish",
            dir.join("ingest"),
        ));
        state.drive = Some(drive.clone());
        Self {
            dir,
            state,
            drive,
            uploads,
        }
    }

    async fn sync(&self, files: &[(&str, &str, &str)]) {
        let listing: Vec<_> = files
            .iter()
            .map(|(path, id, time)| {
                serde_json::json!({ "Path": path, "ID": id, "Size": 10, "ModTime": time })
            })
            .collect();
        fs::write(
            self.dir.join("listing.json"),
            serde_json::to_vec(&listing).unwrap(),
        )
        .unwrap();
        super::sync(&self.state, &self.drive).await;
    }

    fn count(&self, sql: &str) -> i64 {
        self.state
            .db
            .lock()
            .unwrap()
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    }

    fn work_is_empty(&self) -> bool {
        !Path::new(&self.drive.work).exists()
            || fs::read_dir(&self.drive.work).unwrap().count() == 0
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[tokio::test]
async fn imports_once_and_reports_what_is_safe_to_delete() {
    let setup = Setup::new().await;
    let files = [
        ("public/Haldi/a.JPG", "1", "t1"),
        ("clients/riya-amit/b.jpg", "2", "t1"),
        ("public/Haldi/corrupt.jpg", "3", "t1"),
        ("public/Haldi/film.mov", "4", "t1"),
        ("stray.jpg", "5", "t1"),
    ];
    setup.sync(&files).await;

    assert_eq!(setup.count("SELECT COUNT(*) FROM media"), 2);
    assert_eq!(
        setup.count(
            "SELECT COUNT(*) FROM albums WHERE slug = 'haldi' AND visibility = 'public'
             AND category = 'haldi' AND expires_at IS NULL"
        ),
        1
    );
    assert_eq!(
        setup.count(
            "SELECT COUNT(*) FROM albums WHERE slug = 'riya-amit' AND visibility = 'unlisted'
             AND expires_at - created_at = 30 * 86400"
        ),
        1
    );
    assert_eq!(setup.count("SELECT COUNT(*) FROM uploads"), 0);
    assert_eq!(setup.drive.progress().imported, 2);
    assert_eq!(setup.drive.progress().failures.len(), 2);
    assert!(setup.work_is_empty());

    let puts = setup.uploads.lock().unwrap().len();
    assert_eq!(puts, 4);
    setup.sync(&files).await;
    assert_eq!(setup.drive.progress().imported, 0);
    assert_eq!(setup.uploads.lock().unwrap().len(), puts);

    let Json(status) = status(State(setup.state.clone())).await.ok().unwrap();
    let folder = |path: &str| status.folders.iter().find(|f| f.path == path).unwrap();
    // Two of the three files in it could not be imported.
    assert_eq!(folder("public/Haldi").synced, 1);
    assert!(!folder("public/Haldi").safe_to_delete);
    // Complete, but the client can still download from Drive.
    assert_eq!(folder("clients/riya-amit").synced, 1);
    assert!(!folder("clients/riya-amit").safe_to_delete);

    setup
        .state
        .db
        .lock()
        .unwrap()
        .execute(
            "UPDATE albums SET expires_at = 1 WHERE slug = 'riya-amit'",
            [],
        )
        .unwrap();
    let Json(later) = super::status(State(setup.state.clone()))
        .await
        .ok()
        .unwrap();
    assert!(later.folders[0].safe_to_delete, "{}", later.folders[0].path);
}

#[tokio::test]
async fn changed_files_are_replaced_and_deleted_ones_stay_deleted() {
    let setup = Setup::new().await;
    setup.sync(&[("public/haldi/a.jpg", "1", "t1")]).await;
    let first: String = setup
        .state
        .db
        .lock()
        .unwrap()
        .query_row("SELECT id FROM media", [], |row| row.get(0))
        .unwrap();

    setup.sync(&[("public/haldi/a.jpg", "1", "t2")]).await;
    assert_eq!(setup.count("SELECT COUNT(*) FROM media"), 1);
    assert_eq!(
        setup.count(&format!("SELECT COUNT(*) FROM media WHERE id = '{first}'")),
        0
    );

    setup
        .state
        .db
        .lock()
        .unwrap()
        .execute("DELETE FROM media", [])
        .unwrap();
    setup.sync(&[("public/haldi/a.jpg", "1", "t2")]).await;
    assert_eq!(setup.count("SELECT COUNT(*) FROM media"), 0);
}

#[tokio::test]
async fn stops_at_the_quota_and_protects_client_albums() {
    let mut setup = Setup::new().await;
    setup
        .state
        .db
        .lock()
        .unwrap()
        .execute_batch(
            "INSERT INTO albums (id, slug, title, category, visibility, created_at)
             VALUES ('p', 'riya', 'Riya', 'x', 'public', 0)",
        )
        .unwrap();
    setup.sync(&[("clients/riya/a.jpg", "1", "t")]).await;
    assert!(
        setup.drive.progress().failures[0]
            .reason
            .contains("visibility public")
    );

    setup.state.soft_limit_bytes = 10;
    setup.sync(&[("public/haldi/a.jpg", "2", "t")]).await;
    assert_eq!(
        setup.drive.progress().failures[0].reason,
        "storage soft limit reached"
    );
    assert!(setup.uploads.lock().unwrap().is_empty());
    assert!(setup.work_is_empty());
}

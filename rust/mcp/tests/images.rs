//! HE-148, HE-153: the `images` server on the board, as a run calls it: the cases of apps/server/src/images/
//! Images.test.ts. Antigravity is a stand-in launcher: a shell script in `huntaway acp-run`'s place that records what it
//! was given, writes an image where Antigravity keeps a session's, and prints the turn as the adapter does. Nothing
//! reaches a real account.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::{AT, TestMcp};
use huntaway_board::attachments::referenced;
use huntaway_board::{Areas, Fail};
use huntaway_mcp::calls::CallInput;
use huntaway_mcp::images::model::{ImageModel, ModelConfig};
use huntaway_mcp::images::{Images, tools};
use huntaway_mcp::jsonrpc::{RpcId, call_result};
use huntaway_mcp::servers::Defined;
use huntaway_mcp::tool::Audience;
use huntaway_platform::proc::write_executable;
use huntaway_prompts::texts::server_info::IMAGES_INSTRUCTIONS;
use huntaway_protocol::errors::RpcError;
use huntaway_runs::task_tmp::TaskTmp;
use huntaway_runs::{NewRun, RunKind, RunPhase};
use huntaway_shared::images::generated_image;
use huntaway_store::datadir::DataDir;
use serde_json::{Value, json};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\x0d";

/// What the stand-in's turn comes to.
#[derive(Clone, Copy, PartialEq)]
enum How {
    Image,
    Nothing,
    SignedOut,
    TextFile,
}

fn launcher(dir: &str, how: How) -> String {
    let only = |is: How, text: &str| {
        if how == is {
            text.to_owned()
        } else {
            String::new()
        }
    };
    format!(
        r#"#!/bin/sh
turn_dir=$(dirname "$2")
staged=
for f in "$turn_dir"/source.*; do
  [ -f "$f" ] && staged="$(basename "$f"):$(wc -c < "$f" | tr -d ' ')"
done
{{ echo "home=$GEMINI_HOME"; echo "staged=$staged"; cat "$2"; echo; cat; echo; }} >> {dir}/seen
{signed_out}
brain={dir}/.gemini/antigravity-cli/brain/s-1
mkdir -p "$brain"
{image}
{text_file}
echo '{{"method":"thread/started","params":{{"thread":{{"id":"s-1"}}}}}}'
echo '{{"method":"item/completed","params":{{"item":{{"type":"agentMessage","text":"I would rather not."}}}}}}'
echo '{{"method":"turn/completed","params":{{"turn":{{"id":"t","status":"completed"}}}}}}'
"#,
        signed_out = only(How::SignedOut, "exit 3"),
        image = only(
            How::Image,
            r#"printf '\377\330\377\340jpeg' > "$brain/barn_1.jpg""#
        ),
        text_file = only(
            How::TextFile,
            r#"echo "not an image" > "$brain/barn_1.jpg""#
        ),
    )
}

/// The board on a host whose Antigravity does as it's told.
struct Board {
    t: TestMcp,
    areas: Arc<Areas>,
    images: Arc<Images>,
    tmp: TaskTmp,
    /// The host's home, with the stand-ins in it.
    dir: PathBuf,
}

/// An agent of a task's.
struct Agent {
    task: String,
    run: String,
}

/// What a call came to.
struct Said {
    text: String,
    error: bool,
    /// The types of the images it showed.
    images: Vec<String>,
}

impl Board {
    /// `cli` false: the host has no `agy` of its own.
    fn new(how: How, cli: bool) -> Board {
        Board::with(how, cli, |_| {})
    }

    fn with(how: How, cli: bool, change: impl FnOnce(&mut ModelConfig)) -> Board {
        let t = TestMcp::new();
        // Its real path, as a file's is compared with its folder's.
        let dir = t.tmp.path().canonicalize().unwrap().join("home");
        std::fs::create_dir(&dir).unwrap();
        let at = dir.to_str().unwrap().to_owned();
        write_executable(dir.join("huntaway"), launcher(&at, how)).unwrap();
        if cli {
            std::fs::write(dir.join("agy"), "").unwrap();
        }
        let data = dir.join("data");
        std::fs::create_dir(&data).unwrap();
        let areas = Arc::new(Areas::new(
            t.db.clone(),
            DataDir::at(&data),
            dir.clone(),
            false,
        ));
        let tasks_tmp = || TaskTmp::new(t.db.clone(), &dir, None, &data);
        let mut config = ModelConfig {
            exe: Some(format!("{at}/huntaway")),
            no_agents: false,
            antigravity_bin: format!("{at}/agy"),
            path: String::new(),
            home: dir.clone(),
            tmp_dir: dir.clone(),
            agent_env: vec![("GEMINI_HOME".into(), None)],
        };
        change(&mut config);
        let model = ImageModel::new(config, t.db.clone());
        let images = Arc::new(Images::new(areas.clone(), model, tasks_tmp()));
        tools::register(&t.servers, &images);
        let tmp = tasks_tmp();
        Board {
            t,
            areas,
            images,
            tmp,
            dir,
        }
    }

    fn seen(&self) -> String {
        std::fs::read_to_string(self.dir.join("seen")).unwrap()
    }

    /// A running agent of `task`.
    fn agent(&self, task: &str) -> Agent {
        let run = self
            .t
            .runs
            .insert(&NewRun {
                id: uuid::Uuid::new_v4().to_string(),
                task_id: task.into(),
                kind: RunKind::Prompt,
                hops: 0,
                created_at: AT.into(),
            })
            .unwrap();
        self.t.runs.set_phase(&run.id, RunPhase::Running).unwrap();
        let folder = self.t.dirs.folder(&run.id);
        folder.make().unwrap();
        folder.create_input().unwrap();
        Agent {
            task: task.into(),
            run: run.id,
        }
    }

    /// A new task of profile `who`, in the project named `project` (with a repository's folder) or in none.
    fn caller(&self, who: &str, project: Option<&str>) -> Agent {
        self.t.exec(
            "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES (?1, ?1, ?2)",
            &[&who, &AT],
        );
        if let Some(p) = project {
            let repo = self.repo(p);
            std::fs::create_dir_all(&repo).unwrap();
            self.t.exec(
                "INSERT OR IGNORE INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at)
                 VALUES (?1, ?2, ?1, upper(substr(?1, 1, 3)), ?3, '/tmp/scratch', '/tmp/wt', ?4)",
                &[&p, &who, &repo.to_str().unwrap(), &AT],
            );
        }
        let task = uuid::Uuid::new_v4().to_string();
        self.t.exec(
            "INSERT INTO tasks (id, profile_id, project_id, number, title, status, running, last_activity_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, (SELECT count(*) + 1 FROM tasks WHERE project_id = ?3), 'A task', 'in_progress', 1, ?4, ?4, ?4)",
            &[&task, &who, &project, &AT],
        );
        self.agent(&task)
    }

    fn repo(&self, project: &str) -> PathBuf {
        self.dir.join(format!("repo-{project}"))
    }

    async fn call(&self, agent: &Agent, tool: &str, args: Value) -> Said {
        let result = self
            .t
            .calls
            .call(CallInput {
                call_id: uuid::Uuid::new_v4().to_string(),
                run: agent.run.clone(),
                server: "images".into(),
                tool: tool.into(),
                args,
                answer: None,
            })
            .await;
        let result = call_result(&result, "images");
        let content = result["content"].as_array().expect("a tool's result");
        let of = |kind: &str, field: &str| -> Vec<String> {
            content
                .iter()
                .filter(|c| c["type"] == kind)
                .map(|c| c[field].as_str().unwrap().to_owned())
                .collect()
        };
        Said {
            text: of("text", "text").join("\n"),
            error: result["isError"] == true,
            images: of("image", "mimeType"),
        }
    }

    /// The id of the image a `generate_image` call made.
    async fn made(&self, agent: &Agent, more: Value) -> String {
        let said = self.call(agent, "generate_image", barn(more)).await;
        assert!(!said.error, "{}", said.text);
        generated_image(&said.text).expect(&said.text).id
    }

    fn gallery(&self, project: &str) -> Vec<huntaway_protocol::contracts::ProjectImage> {
        self.images.list(project).unwrap()
    }
}

fn barn(more: Value) -> Value {
    let mut args = json!({ "title": "Red barn!", "prompt": "a red barn at dusk" });
    for (k, v) in more.as_object().unwrap() {
        args[k] = v.clone();
    }
    args
}

/// The `images` events since `watch`, without their numbers.
fn image_events(watch: &mut huntaway_platform::events::Watch) -> Vec<Value> {
    let mut seen = vec![];
    while let Ok(event) = watch.live.try_recv() {
        let mut v = serde_json::to_value(&event).unwrap();
        if v["type"] == "images" {
            v.as_object_mut().unwrap().remove("seq");
            seen.push(v);
        }
    }
    seen
}

#[tokio::test]
async fn a_profile_of_claudes_alone_generates_one_with_the_hosts_antigravity() {
    let b = Board::new(How::Image, true);
    let c = b.caller("ivan", Some("Board"));
    assert_eq!(
        b.t.servers.defined().await,
        [Defined {
            name: "images".into(),
            pre_approved: true,
            tools: tools::IMAGE_TOOLS.map(str::to_owned).to_vec(),
        }]
    );
    let mut events = b.t.db.events().watch(None);
    let said = b
        .call(
            &c,
            "generate_image",
            barn(json!({ "aspect_ratio": "16:9" })),
        )
        .await;
    assert!(!said.error, "{}", said.text);
    assert_eq!(said.images, ["image/jpeg"]);
    assert!(said.text.contains("attached to your task"));
    let file = generated_image(&said.text).expect(&said.text);
    assert_eq!(file.name, "red-barn.jpg");
    let copy = said
        .text
        .lines()
        .find_map(|l| l.strip_prefix("A copy you can use: "))
        .expect(&said.text);
    assert_eq!(std::fs::read(copy).unwrap().len(), 8);
    assert!(copy.ends_with(&format!("/images/{}-red-barn.jpg", &file.id[..8])));
    assert_eq!(
        image_events(&mut events),
        [json!({ "type": "images", "project_id": "Board" })]
    );

    let gallery = b.gallery("Board");
    let mut row = serde_json::to_value(&gallery).unwrap();
    row[0].as_object_mut().unwrap().remove("created_at");
    assert_eq!(
        row,
        json!([{
            "id": file.id, "project_id": "Board", "task_id": c.task, "attached": true, "title": "Red barn!",
            "prompt": "a red barn at dusk", "aspect_ratio": "16:9", "name": "red-barn.jpg", "size": 8,
        }])
    );
    assert_eq!(b.images.of_task(&c.task).unwrap(), gallery);

    // What Antigravity was given: its own command line and account, no servers, nobody to ask.
    let seen = b.seen();
    let program = format!(
        r#""program":"{}/agy","args":["acp"]"#,
        b.dir.to_str().unwrap()
    );
    for part in [
        "home=\n",
        program.as_str(),
        r#""input":false"#,
        r#""mcp_servers":[]"#,
        "Aspect ratio: 16:9.",
        "a red barn at dusk",
    ] {
        assert!(seen.contains(part), "{part} in {seen}");
    }
    // Its temp folder is gone.
    assert!(!std::fs::read_dir(&b.dir).unwrap().any(|e| {
        let name = e.unwrap().file_name();
        name.to_string_lossy().starts_with("huntaway-image-")
    }));
}

#[tokio::test]
async fn uses_the_profiles_antigravity_account_when_it_has_one_without_the_hosts() {
    let b = Board::new(How::Image, false);
    let c = b.caller("ivan", Some("Board"));
    assert_eq!(b.t.servers.defined().await, [], "no account, no server");
    assert!(
        b.call(&c, "generate_image", barn(json!({})))
            .await
            .text
            .contains("images")
    );
    let work = format!("{}/work", b.dir.to_str().unwrap());
    b.t.exec(
        "INSERT INTO agent_configs (id, name, agent, command, config_dir, created_at)
         VALUES ('other', 'other', 'acp', 'my-agent --acp', '', ?1), ('agy', 'agy', 'acp', NULL, ?2, ?1)",
        &[&AT, &work],
    );
    b.t.exec(
        r#"UPDATE profiles SET claude_config_ids = '["other","agy"]' WHERE id = 'ivan'"#,
        &[],
    );
    assert_eq!(b.t.servers.defined().await.len(), 1);
    b.made(&c, json!({})).await;
    let seen = b.seen();
    assert!(seen.contains(&format!("home={work}\n")), "{seen}");
    assert!(seen.contains(r#""program":"agy""#), "{seen}");
}

#[tokio::test]
async fn a_draft_stays_off_the_task_until_its_attached_by_its_own_task_only() {
    let b = Board::new(How::Image, true);
    let c = b.caller("ivan", Some("Board"));
    let list = |a| b.call(a, "list_images", json!({}));
    assert!(list(&c).await.text.contains("no images yet"));
    let id = b.made(&c, json!({ "attach": false })).await;
    assert_eq!(b.images.of_task(&c.task).unwrap(), []);
    assert!(list(&c).await.text.contains("by your task, not attached"));

    // Another task of the project sees it.
    let second = b.caller("ivan", Some("Board"));
    let listed = list(&second).await.text;
    assert!(
        listed.contains(&id) && listed.contains("by BOA-1,"),
        "{listed}"
    );
    let got = b.call(&second, "get_image", json!({ "id": id })).await;
    assert_eq!(got.images, ["image/jpeg"]);
    assert!(
        got.text
            .starts_with("Red barn!: a red barn at dusk\nA copy you can use: ")
    );
    let refused = b.call(&second, "attach_image", json!({ "id": id })).await;
    assert!(refused.text.contains("only to the task that generated it"));

    let mut events = b.t.db.events().watch(None);
    let on = b.call(&c, "attach_image", json!({ "id": id })).await;
    assert!(on.text.contains("attached to your task"));
    assert_eq!(b.images.of_task(&c.task).unwrap().len(), 1);
    assert_eq!(image_events(&mut events).len(), 1);
    b.call(&c, "attach_image", json!({ "id": id })).await;
    assert_eq!(image_events(&mut events).len(), 0, "nothing changed");
    let off = b
        .call(&c, "attach_image", json!({ "id": id, "attached": false }))
        .await;
    assert!(off.text.contains("off your task"));
    assert_eq!(b.images.of_task(&c.task).unwrap(), []);
    assert_eq!(b.gallery("Board").len(), 1);
}

#[tokio::test]
async fn another_projects_gallery_is_its_own_and_a_review_or_a_thread_in_no_project_has_none() {
    let b = Board::new(How::Image, true);
    let c = b.caller("ivan", Some("Board"));
    let id = b.made(&c, json!({})).await;
    let stranger = b.caller("ann", Some("Other"));
    for tool in ["get_image", "attach_image"] {
        let said = b.call(&stranger, tool, json!({ "id": id })).await;
        assert!(said.text.contains("no image"), "{}", said.text);
    }
    let alone = b.caller("bob", None);
    assert!(
        b.call(&alone, "generate_image", barn(json!({})))
            .await
            .error
    );
    b.t.exec("UPDATE tasks SET kind = 'review' WHERE id = ?1", &[&c.task]);
    assert!(b.call(&c, "generate_image", barn(json!({}))).await.error);
    assert_eq!(b.gallery("Board").len(), 1);
}

#[tokio::test]
async fn the_server_says_what_it_is_to_those_it_is_offered_to() {
    let b = Board::new(How::Image, true);
    let c = b.caller("ivan", Some("Board"));
    let alone = b.caller("bob", None);
    let reviewer = b.caller("ivan", Some("Board"));
    b.t.exec(
        "UPDATE tasks SET kind = 'review' WHERE id = ?1",
        &[&reviewer.task],
    );
    let ask = async |run: &str, method: &str| {
        let params = json!({ "protocolVersion": "2025-06-18" });
        let id: RpcId = serde_json::from_value(json!(1)).unwrap();
        b.t.servers
            .answer_for("images", Audience::Thread, &id, method, &params, None, run)
            .await["result"]
            .clone()
    };
    for (agent, offered) in [(&c, true), (&alone, false), (&reviewer, false)] {
        let hello = ask(&agent.run, "initialize").await;
        assert_eq!(hello["serverInfo"]["name"], "huntaway-images");
        assert_eq!(
            hello.get("instructions").and_then(Value::as_str),
            offered.then_some(IMAGES_INSTRUCTIONS)
        );
        let tools = ask(&agent.run, "tools/list").await["tools"].clone();
        let names: Vec<&str> = tools
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        let all: &[&str] = if offered { &tools::IMAGE_TOOLS } else { &[] };
        assert_eq!(names, all);
    }
    assert_eq!(b.t.servers.max_request_bytes("images"), Some(1024 * 1024));
}

#[tokio::test]
async fn a_host_that_runs_no_agents_makes_no_images() {
    let b = Board::with(How::Image, true, |c| c.no_agents = true);
    let c = b.caller("ivan", Some("Board"));
    assert_eq!(b.t.servers.defined().await, []);
    let said = b.call(&c, "generate_image", barn(json!({}))).await;
    assert!(said.error);
    assert!(
        said.text
            .contains("This host has no Antigravity CLI (agy) to generate images with."),
        "{}",
        said.text
    );
    assert!(!b.dir.join("seen").exists());
}

#[tokio::test]
async fn the_gallery_keeps_a_deleted_tasks_images_and_their_files_until_theyre_removed() {
    let b = Board::new(How::Image, true);
    let c = b.caller("ivan", Some("Board"));
    let id = b.made(&c, json!({})).await;
    let kept = || b.t.db.read(referenced).unwrap().contains(&id);
    b.t.exec("DELETE FROM tasks WHERE id = ?1", &[&c.task]);
    let gallery = b.gallery("Board");
    assert_eq!(gallery.len(), 1);
    assert_eq!((&gallery[0].id, &gallery[0].task_id), (&id, &None));
    assert!(kept());
    b.images.remove(&id).unwrap();
    assert_eq!(b.gallery("Board"), []);
    assert!(!kept());
    for gone in [
        b.images.remove(&id).unwrap_err(),
        b.images.attach(&id, true).unwrap_err(),
    ] {
        assert_eq!(gone, Fail::Error(RpcError::not_found("image", &id)));
    }
    assert_eq!(b.gallery("none"), []);
}

#[tokio::test]
async fn edits_a_gallery_image_or_a_local_one_into_a_new_gallery_entry() {
    let b = Board::new(How::Image, true);
    let c = b.caller("ivan", Some("Board"));

    // 1. An existing gallery image by id.
    let original = b.made(&c, json!({})).await;
    let mut events = b.t.db.events().watch(None);
    let edited = b
        .call(
            &c,
            "edit_image",
            json!({ "id": original, "title": "Barn in snow", "prompt": "add falling snow to the scene", "aspect_ratio": "16:9" }),
        )
        .await;
    assert!(!edited.error, "{}", edited.text);
    assert_eq!(edited.images, ["image/jpeg"]);
    let file = generated_image(&edited.text).expect(&edited.text);
    assert_ne!(file.id, original);
    assert_eq!(file.name, "barn-in-snow.jpg");
    assert_eq!(b.gallery("Board").len(), 2);
    assert_eq!(
        image_events(&mut events),
        [json!({ "type": "images", "project_id": "Board" })]
    );
    let seen = b.seen();
    for part in [
        "staged=source.jpg:8\n",
        "/source.jpg with your image generation tool",
        "add falling snow to the scene",
        "Aspect ratio: 16:9.",
    ] {
        assert!(seen.contains(part), "{part} in {seen}");
    }

    // 2. A relative file inside the task's workspace, kept as a draft.
    let assets = b.repo("Board").join("assets");
    std::fs::create_dir(&assets).unwrap();
    std::fs::write(assets.join("logo.png"), PNG).unwrap();
    let from_repo = b
        .call(
            &c,
            "edit_image",
            json!({ "path": "assets/logo.png", "title": "Dark logo", "prompt": "invert to dark mode", "attach": false }),
        )
        .await;
    assert!(!from_repo.error, "{}", from_repo.text);
    let draft = generated_image(&from_repo.text).expect(&from_repo.text).id;
    assert_eq!(b.gallery("Board").len(), 3);
    assert_eq!(b.images.of_task(&c.task).unwrap().len(), 2);
    assert!(!b.images.get(&draft).unwrap().unwrap().attached);
    assert!(b.seen().contains("staged=source.png:12\n"));

    // 3. An image in the task's temp folder. 4. An attachment the task refers to.
    let shot = format!("{}/shot.png", b.tmp.ensure(&c.task).unwrap());
    std::fs::write(&shot, PNG).unwrap();
    let pasted = b.areas.attachments_save("pasted.png", PNG).unwrap().path;
    b.t.exec(
        "UPDATE tasks SET description = 'Please edit ' || ?2 WHERE id = ?1",
        &[&c.task, &pasted],
    );
    for path in [shot, pasted] {
        let args = json!({ "path": path, "title": "Cleaned", "prompt": "crop the border" });
        let said = b.call(&c, "edit_image", args).await;
        assert!(!said.error, "{}", said.text);
    }
    assert_eq!(b.gallery("Board").len(), 5);
}

#[tokio::test]
async fn refuses_invalid_edits_and_paths_outside_the_tasks_folders() {
    let b = Board::new(How::Image, true);
    let c = b.caller("ivan", Some("Board"));
    let id = b.made(&c, json!({})).await;
    let edit = async |agent: &Agent, from: Value| {
        let mut args = json!({ "title": "X", "prompt": "make blue" });
        for (k, v) in from.as_object().unwrap() {
            args[k] = v.clone();
        }
        let said = b.call(agent, "edit_image", args).await;
        assert!(said.error, "{}", said.text);
        said.text
    };

    // Missing both id and path, or giving both.
    assert!(edit(&c, json!({})).await.contains("Give either id"));
    let both = edit(&c, json!({ "id": id, "path": "a.png" })).await;
    assert!(both.contains("not both"), "{both}");

    // Another project's gallery image.
    let stranger = b.caller("ann", Some("Other"));
    let theirs = edit(&stranger, json!({ "id": id })).await;
    assert!(theirs.contains("no image"), "{theirs}");

    // A file outside the task's workspace, temp folder and attachments, and a link to it from inside.
    let outside = b.dir.join("outside.png");
    std::fs::write(&outside, PNG).unwrap();
    let repo = b.repo("Board");
    std::os::unix::fs::symlink(&outside, repo.join("escape.png")).unwrap();
    for path in [
        outside.to_str().unwrap(),
        "escape.png",
        "../outside.png",
        &format!("{}/../outside.png", repo.to_str().unwrap()),
    ] {
        let said = edit(&c, json!({ "path": path })).await;
        assert!(said.contains("must be inside"), "{path}: {said}");
    }

    // Not an image, not a file, not there.
    std::fs::write(repo.join("notes.txt"), "hello").unwrap();
    for (path, why) in [
        (
            "notes.txt",
            "notes.txt isn't a supported image (PNG, JPEG, WebP or GIF).".to_owned(),
        ),
        (".", ". isn't a file.".into()),
        (
            "none.png",
            format!(
                "Can't read image at none.png: NotFound: FileSystem.realPath ({}/none.png)",
                repo.to_str().unwrap()
            ),
        ),
    ] {
        let said = edit(&c, json!({ "path": path })).await;
        assert!(said.contains(&why), "{path}: {said}");
    }
    too_large(&repo.join("huge.png"));
    let huge = edit(&c, json!({ "path": "huge.png" })).await;
    assert!(huge.contains("larger than 10 MB"), "{huge}");

    // A thread in no project, or a review.
    let alone = b.caller("bob", None);
    edit(&alone, json!({ "id": id })).await;
    b.t.exec("UPDATE tasks SET kind = 'review' WHERE id = ?1", &[&c.task]);
    edit(&c, json!({ "id": id })).await;
    assert_eq!(b.gallery("Board").len(), 1);
}

/// A file a byte larger than an attachment may be (sparse).
fn too_large(path: &Path) {
    let file = std::fs::File::create(path).unwrap();
    file.set_len(10 * 1024 * 1024 + 1).unwrap();
}

#[tokio::test]
async fn says_why_theres_no_image() {
    for (how, says) in [
        (How::SignedOut, "sign in"),
        (How::Nothing, "made no image. It said: I would rather not."),
        (How::TextFile, "isn't an image"),
    ] {
        let b = Board::new(how, true);
        let c = b.caller("ivan", Some("Board"));
        let said = b.call(&c, "generate_image", barn(json!({}))).await;
        assert!(said.error);
        assert!(said.text.contains(says), "{}", said.text);
        assert_eq!(b.gallery("Board"), []);
    }
}

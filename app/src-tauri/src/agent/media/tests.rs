use draggy_agent::resume::StepImage;
use draggy_agent::task_manager::Attachment;
use draggy_agent_tools::EnglishText;

use super::*;

/// `patchStep` in image.ts keeps the row's own fields, so the start the loop gave it survives each progress report.
#[test]
fn a_progress_report_keeps_when_the_picture_s_row_started() {
    let info = json!({ "prompt": "a fox", "status": "loading-model" })
        .as_object()
        .cloned()
        .expect("an object");
    let mut shown = image_step("s1", &info);
    shown.extra.insert("startedAt".to_owned(), json!(1_000.0));
    let mut steps = vec![shown];
    replace_step(&mut steps, "s1", image_step("s1", &info));
    assert_eq!(steps[0].extra.get("startedAt"), Some(&json!(1_000.0)));
}

fn picture(id: &str, source: ImageSource) -> ChatImage {
    ChatImage {
        id: id.to_owned(),
        label: "a fox".to_owned(),
        source,
    }
}

#[test]
fn output_follows_the_folder_rules() {
    assert_eq!(
        Output::of(true, true, "", "c1"),
        Output::Project("default".to_owned())
    );
    assert_eq!(
        Output::of(false, true, "w", "c1"),
        Output::ChatFolder("c1".to_owned())
    );
    assert_eq!(Output::of(false, true, "w", ""), Output::Created);
    assert_eq!(
        Output::ChatFolder("c1".to_owned()).workspace().as_deref(),
        Some("chat:c1")
    );
}

#[test]
fn numbers_read_as_number_arg_does() {
    assert_eq!(number_arg(Some(&json!(512))), Some(512.0));
    assert_eq!(number_arg(Some(&json!(" 64 "))), Some(64.0));
    assert_eq!(number_arg(Some(&json!(""))), None);
    assert_eq!(number_arg(Some(&json!(null))), None);
    assert_eq!(number_arg(Some(&json!("big"))), None);
    assert_eq!(js_number(512.0), json!(512));
}

#[test]
fn a_project_picture_goes_to_its_default_path() {
    let args = json!({ "prompt": " A Café, at night ", "width": "768", "overwrite": "true", "title": "  Night  " });
    let job = plan_image(&args, &Output::Project("w1".to_owned()), &[], "c1", "r1", 7).unwrap();
    assert_eq!(
        job.target.as_deref(),
        Some("assets/generated/a-cafe-at-night.png")
    );
    assert_eq!(
        job.request,
        json!({
            "requestId": "r1",
            "prompt": "A Café, at night",
            "width": 768,
            "fitModel": true,
            "destination": {
                "kind": "project", "workspaceId": "w1", "path": "assets/generated/a-cafe-at-night.png",
                "chatId": "c1", "overwrite": true
            },
        })
    );
    assert_eq!(job.info["title"], json!("Night"));
    assert_eq!(job.info["imageId"], json!("img_1"));
}

#[test]
fn a_reference_starts_from_its_picture_with_the_low_strength() {
    let images = [picture(
        "img_1",
        ImageSource::Created("/data/created_files/fox.png".to_owned()),
    )];
    let args = json!({ "prompt": "fox", "reference_image": " IMG_1 " });
    let job = plan_image(&args, &Output::Created, &images, "c1", "r1", 0).unwrap();
    assert_eq!(
        job.request["init"],
        json!({ "kind": "created", "path": "/data/created_files/fox.png" })
    );
    assert_eq!(job.request["strength"], json!(0.35));
    assert_eq!(job.request["destination"], json!({ "kind": "chat" }));
    assert_eq!(job.reference.as_deref(), Some("img_1"));

    let missing = plan_image(
        &json!({ "prompt": "x", "reference_image": "img_9" }),
        &Output::Created,
        &images,
        "c",
        "r",
        0,
    );
    assert_eq!(
        missing.unwrap_err(),
        "TOOL RESULT (generate_image): There is no picture img_9 in this chat. Pictures: img_1."
    );
    let none = plan_image(
        &json!({ "prompt": "x", "reference_image": "img_1" }),
        &Output::Created,
        &[],
        "c",
        "r",
        0,
    );
    assert!(
        none.unwrap_err()
            .ends_with(" No picture has been made or attached yet.")
    );
}

#[test]
fn progress_and_the_end_shape_the_step() {
    let mut info = Map::from_iter([
        ("prompt".to_owned(), json!("fox")),
        ("status".to_owned(), json!("loading-model")),
    ]);
    apply_progress(&mut info, &json!({ "status": "queued" }));
    assert_eq!(
        (info["status"].clone(), info["queuePosition"].clone()),
        (json!("queued"), json!(0))
    );
    assert_eq!(image_step("s1", &info).is_complete, Some(false));
    apply_progress(&mut info, &json!({ "status": "generating" }));
    assert!(!info.contains_key("queuePosition"));

    let done =
        json!({ "success": true, "path": "/p/fox.png", "width": 512, "height": 512, "seed": 4 });
    finish_info(&mut info, &done, "created", &EnglishText);
    let step = image_step("s1", &info);
    assert_eq!(step.is_complete, Some(true));
    let image: StepImage = step.image.unwrap();
    assert_eq!(
        (image.status.as_str(), image.path.as_deref()),
        ("done", Some("/p/fox.png"))
    );
    assert_eq!(image.extra["location"], json!("created"));
}

#[test]
fn failures_read_as_the_window_words_them() {
    let memory = json!({ "success": false, "code": "E_VRAM", "params": { "needGB": "6.5" } });
    assert_eq!(
        image_failure(&memory, &EnglishText),
        "imageErrorMemory [engineErrorLink](https://docs.draggy.org/error#image-out-of-memory)"
    );
    struct Words;
    impl TextLookup for Words {
        fn text(&self, key: &str) -> String {
            match key {
                "imageErrorPath" => "That path cannot be used: {reason}",
                "imageErrorFailed" => "The image engine could not draw this: {reason}{missing}",
                other => other,
            }
            .to_owned()
        }
    }
    let path = json!({ "code": "E_PATH", "error": "outside" });
    assert_eq!(
        image_failure(&path, &Words),
        "That path cannot be used: outside"
    );
    let odd = json!({ "code": "E_ODD", "error": " broke " });
    assert_eq!(
        image_failure(&odd, &Words),
        "The image engine could not draw this: broke"
    );
}

#[test]
fn a_cloud_models_failure_reads_as_the_shared_fixture_says() {
    struct Slots;
    impl TextLookup for Slots {
        fn text(&self, key: &str) -> String {
            match key {
                "engineErrorLink" => "More".to_owned(),
                key => format!("{key} {{provider}}: {{text}}"),
            }
        }
    }
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../../shared/fixtures/tools/image-cloud-failure.json"
    ))
    .unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let expected = &case["expected"];
        let said = |field: &str| expected["params"][field].as_str().unwrap();
        let wanted = format!(
            "{} {}: {} [More](https://docs.draggy.org/error#{})",
            expected["key"].as_str().unwrap(),
            said("provider"),
            said("text"),
            expected["article"].as_str().unwrap(),
        );
        let input = &case["input"];
        assert_eq!(image_failure(input, &Slots), wanted, "{}", case["name"]);
    }
}

/// What the model reads after a picture, as `imageTool.test.ts` reads it from the TypeScript `generate_image`.
#[test]
fn results_read_as_the_shared_fixture_says() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../../shared/fixtures/tools/image-result.json"
    ))
    .unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let input = &case["input"];
        assert_eq!(
            image_result(
                &input["result"],
                input["imageId"].as_str().unwrap(),
                input["title"].as_str(),
                input["reference"].as_str(),
                input["target"].as_str(),
            ),
            case["expected"]["text"].as_str().unwrap(),
            "{}",
            case["name"]
        );
    }
}

#[test]
fn chat_pictures_are_numbered_attachments_first() {
    let done = SearchStep {
        kind: "image".to_owned(),
        image: Some(StepImage {
            status: "done".to_owned(),
            prompt: "a fox".to_owned(),
            path: Some("art/fox.png".to_owned()),
            extra: Map::from_iter([("location".to_owned(), json!("project"))]),
        }),
        ..SearchStep::default()
    };
    let message = Message {
        attachments: Some(vec![
            Attachment {
                name: "cat.png".to_owned(),
                kind: "image/png".to_owned(),
                content: "QUJD".to_owned(),
            },
            Attachment {
                name: "notes.txt".to_owned(),
                kind: "text/plain".to_owned(),
                content: "hi".to_owned(),
            },
        ]),
        steps: Some(vec![done]),
        ..Message::default()
    };
    let images = chat_images(&[message]);
    assert_eq!(
        images,
        [
            ChatImage {
                id: "img_1".to_owned(),
                label: "cat.png".to_owned(),
                source: ImageSource::Attached("data:image/png;base64,QUJD".to_owned())
            },
            ChatImage {
                id: "img_2".to_owned(),
                label: "a fox".to_owned(),
                source: ImageSource::Project {
                    workspace: "default".to_owned(),
                    path: "art/fox.png".to_owned()
                }
            },
        ]
    );
}

#[test]
fn library_answers_carry_the_passages_and_the_hits() {
    let found = json!({ "success": true, "results": [
        { "name": "a.md", "path": "/d/a.md", "score": 0.9, "heading": "Terms", "text": "Due in May." },
        { "name": "b.md", "path": "/d/b.md", "score": 0.5, "heading": null, "text": "Paid." }
    ]});
    let mut step = SearchStep::default();
    let said = library_result(&found, "deadline", None, &mut step, &EnglishText);
    assert_eq!(
        said,
        "TOOL RESULT (search_library):\n[Passage #1] a.md: Terms\nDue in May.\n\n[Passage #2] b.md\nPaid.\n\nAnswer from these passages. Cite each fact with its passage number in brackets, like [1], and name the file it came from. If they do not contain the answer, say so."
    );
    assert_eq!(
        step.content.as_deref(),
        Some("libraryMatches **2**: deadline")
    );
    assert_eq!(step.library_hits.as_ref().map(Vec::len), Some(2));

    let unknown = json!({ "success": true, "results": [], "unknownSource": true, "sources": [] });
    let mut step = SearchStep::default();
    assert_eq!(
        library_result(&unknown, "x", Some("Work"), &mut step, &EnglishText),
        "TOOL RESULT (search_library): There is no indexed folder called \"Work\". The folders available are: none. Search again without the source argument, or ask the user which folder they mean."
    );
    assert_eq!(step.kind, "error");
    let mut step = SearchStep::default();
    assert_eq!(
        library_result(
            &json!({ "success": false }),
            "x",
            None,
            &mut step,
            &EnglishText
        ),
        "TOOL RESULT (search_library): Failed - the index is unavailable."
    );
    let mut step = SearchStep::default();
    assert!(
        library_result(
            &json!({ "success": true, "results": [] }),
            "x",
            None,
            &mut step,
            &EnglishText
        )
        .starts_with(
            "TOOL RESULT (search_library): Nothing in the user's document library matches \"x\"."
        )
    );
}

/// shared/fixtures/tools/library-citations.json, also run against builtin.ts.
#[test]
fn library_citations_follow_the_shared_fixture() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../../shared/fixtures/tools/library-citations.json"
    ))
    .expect("the fixture parses");
    for case in fixture["cases"].as_array().expect("cases") {
        let (input, expected) = (&case["input"], &case["expected"]);
        let mut step = SearchStep::default();
        let said = library_result(
            &input["reply"],
            input["query"].as_str().unwrap_or_default(),
            None,
            &mut step,
            &EnglishText,
        );
        assert_eq!(
            said,
            expected["output"].as_str().unwrap_or_default(),
            "{}",
            case["name"]
        );
        assert_eq!(step.content.as_deref(), expected["content"].as_str());
        assert_eq!(
            serde_json::to_value(&step.library_hits).expect("hits serialize"),
            expected["libraryHits"],
            "{}",
            case["name"]
        );
    }
}

#[test]
fn chat_videos_keep_their_full_metadata() {
    let hash = "a".repeat(64);
    let meta = json!({ "duration_s": 4.0, "fps": 30.0, "width": 640, "height": 360, "codec": "h264",
            "rotation": 0, "has_audio": true, "frame_count_estimate": 120 });
    let content = format!(
        "{VIDEO_REF_PREFIX}{}",
        json!({ "kind": "video", "hash": hash, "name": "clip.mp4", "meta": meta })
    );
    let clip = Attachment {
        name: "clip.mp4".to_owned(),
        kind: "video/mp4".to_owned(),
        content,
    };
    let message = Message {
        attachments: Some(vec![clip.clone(), clip]),
        ..Message::default()
    };
    let videos = chat_videos(&[message]);
    assert_eq!(videos.len(), 1);
    assert_eq!(videos[0].id, "v1");
    assert!(videos[0].meta.as_ref().is_some_and(|meta| meta.has_audio));
}

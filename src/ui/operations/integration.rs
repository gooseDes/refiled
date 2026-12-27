use super::*;
use adw::prelude::*;
use std::{fs, rc::Rc, time::Duration};

#[test]
#[ignore = "Run with scripts/test-ui.sh in an isolated Wayland session"]
fn window_workflow() {
    assert_eq!(
        std::env::var("REFILED_TEST_SESSION").as_deref(),
        Ok("isolated")
    );
    adw::init().unwrap();
    let app = adw::Application::builder()
        .application_id("local.refiled.WorkflowTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(gio::Cancellable::NONE).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("first.txt"), "abcd").unwrap();
    fs::write(root.join("second.txt"), "other").unwrap();
    fs::create_dir(root.join("target")).unwrap();
    assert!(
        std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x90:rate=12",
                "-t",
                "2",
                "-c:v",
                "ffv1"
            ])
            .arg(root.join("test.mkv"))
            .status()
            .unwrap()
            .success()
    );
    let folder = gio::File::for_path(root);
    let files = [folder.child("first.txt"), folder.child("second.txt")];
    let dest = folder.child("target");
    let state = Window::open_at(
        &app,
        &Rc::new(super::super::Session::default()),
        folder.clone(),
    );
    let window = state.window.upgrade().unwrap();
    glib::MainContext::default().block_on(async {
        let settle = || glib::timeout_future(Duration::from_millis(400));
        for _ in 0..30 {
            if state.entries.borrow().len() == 4 {
                break;
            }
            glib::timeout_future(Duration::from_millis(100)).await;
        }
        settle().await;
        assert_eq!(state.entries.borrow().len(), 4);
        let video = folder.child("test.mkv");
        let data = super::super::media::probe(&video).await.unwrap();
        assert_eq!(data["streams"][0]["width"], 160);
        let icon = state.list_icons.borrow()[video.uri().as_str()]
            .image
            .upgrade()
            .unwrap();
        for _ in 0..30 {
            if icon.paintable().is_some() {
                break;
            }
            glib::timeout_future(Duration::from_millis(100)).await;
        }
        let first = icon.paintable().unwrap();
        let controllers = icon.observe_controllers();
        let motion = (0..controllers.n_items())
            .find_map(|i| {
                controllers
                    .item(i)
                    .and_downcast::<gtk::EventControllerMotion>()
            })
            .unwrap();
        motion.emit_by_name::<()>("motion", &[&(icon.width() as f64 * 0.75), &1f64]);
        settle().await;
        settle().await;
        let scrubbed = icon.paintable().unwrap();
        assert_ne!(first, scrubbed);
        motion.emit_by_name::<()>("leave", &[]);
        assert_ne!(icon.paintable().unwrap(), scrubbed);
        state.reveal_selection(&files[..1]);
        assert!(state.quick_look(false));
        settle().await;
        window.visible_dialog().unwrap().close();
        settle().await;
        for name in [
            "folder-sizes",
            "modified-dates",
            "reopen-shortcut",
            "snap",
            "minimap",
            "quick-look",
            "pocket",
            "video-scrub",
            "history",
        ] {
            let action = window.lookup_action(name).unwrap();
            action.activate(None);
            assert!(!state.feature(name));
            action.activate(None);
            assert!(state.feature(name));
        }
        let side_button = |button: u32| {
            let controllers = window.observe_controllers();
            let click = (0..controllers.n_items())
                .filter_map(|i| controllers.item(i).and_downcast::<gtk::GestureClick>())
                .find(|click| {
                    click.button() == button
                        && click.propagation_phase() == gtk::PropagationPhase::Capture
                })
                .unwrap();
            click.emit_by_name::<()>("pressed", &[&1i32, &0f64, &0f64]);
        };
        state.navigate(dest.clone());
        side_button(8);
        assert!(state.current().equal(&folder));
        side_button(8);
        assert!(state.current().equal(&folder));
        side_button(9);
        assert!(state.current().equal(&dest));
        state.show_properties(dest.clone());
        side_button(8);
        assert!(state.current().equal(&dest));
        window.visible_dialog().unwrap().close();
        settle().await;
        side_button(8);
        assert!(state.current().equal(&folder));
        settle().await;
        state.collect_files(&files);
        state.collect_files(&files);
        assert_eq!(state.tools.pocket.borrow().len(), 2);
        state.set_tag(&files, Some(1));
        state.toggle_split();
        settle().await;
        state.toggle_split();
        for cut in [false, true] {
            let source = files[usize::from(cut)].clone();
            state.enqueue(Job::Paste {
                files: vec![source],
                cut,
                destination: dest.clone(),
                owner: None,
            });
            settle().await;
            assert!(state.operations.cancel.borrow().is_none());
        }
        assert_eq!(state.tools.pocket.borrow().len(), 1);
        assert!(root.join("target/second.txt").is_file());
        state.enqueue(Job::Undo);
        settle().await;
        assert!(root.join("second.txt").is_file());
        let copy = dest.child("first.txt");
        let stamp = copy_stamp(&copy).await.unwrap();
        fs::write(root.join("target/first.txt"), "changed").unwrap();
        state.enqueue(Job::UndoCopy(copy, stamp));
        settle().await;
        assert_eq!(
            fs::read_to_string(root.join("target/first.txt")).unwrap(),
            "changed"
        );
        for show in [
            Window::show_history,
            Window::show_pocket,
            Window::duplicates,
            |w: &Window| w.groups("tag"),
        ] {
            show(&state);
            settle().await;
            window.visible_dialog().unwrap().close();
            settle().await;
        }
        state.view_button.emit_clicked();
        settle().await;
        state.open_in_new_tab(dest.clone());
        settle().await;
        assert_eq!(
            state.file_views.visible_child_name().as_deref(),
            Some("list")
        );
        state.close_current_tab();
        settle().await;
        assert_eq!(
            state.file_views.visible_child_name().as_deref(),
            Some("grid")
        );
        state.reopen_tab();
        assert!(state.current().equal(&dest));
        state.close_current_tab();
        settle().await;
        {
            let mut layout = state.layout.borrow_mut();
            layout.open = true;
            for (i, file) in files.iter().enumerate() {
                layout.positions.insert(
                    file.uri().to_string(),
                    Point::new(180. + 100. * i as f64, 200.),
                );
            }
        }
        state.refresh_canvas_visibility(false);
        state.update_files();
        state.stack_files(&files);
        settle().await;
        assert_eq!(state.layout.borrow().stacks.len(), 1);
        assert!(state.expand_stack(&files[0].uri()));
        settle().await;
        state.pin(&files, true);
        assert_eq!(state.layout.borrow().pins.len(), 2);
        window.close();
    });
}

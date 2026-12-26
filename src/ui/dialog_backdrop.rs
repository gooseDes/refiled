use super::Window;
use adw::prelude::*;
use gtk::{glib, graphene};
use std::rc::Weak;

mod imp {
    use gtk::{glib, prelude::*, subclass::prelude::*};
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    pub struct DialogBackdrop {
        pub(super) child: RefCell<Option<gtk::Widget>>,
        pub(super) blurred: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DialogBackdrop {
        const NAME: &'static str = "RefiledDialogBackdrop";
        type Type = super::DialogBackdrop;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk::BinLayout>();
        }
    }

    impl ObjectImpl for DialogBackdrop {
        fn dispose(&self) {
            if let Some(child) = self.child.take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for DialogBackdrop {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let widget = self.obj();
            let child = self.child.borrow();
            let Some(child) = child.as_ref() else { return };
            if self.blurred.get() {
                snapshot.push_clip(&super::graphene::Rect::new(
                    0.0,
                    0.0,
                    widget.width() as f32,
                    widget.height() as f32,
                ));
                snapshot.push_blur(8.0);
                widget.snapshot_child(child, snapshot);
                snapshot.pop();
                snapshot.pop();
            } else {
                widget.snapshot_child(child, snapshot);
            }
        }
    }
}

glib::wrapper! {
    pub struct DialogBackdrop(ObjectSubclass<imp::DialogBackdrop>)
        @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl DialogBackdrop {
    pub(super) fn new(child: &impl IsA<gtk::Widget>) -> Self {
        use glib::subclass::prelude::ObjectSubclassIsExt;
        let backdrop: Self = glib::Object::new();
        child.set_parent(&backdrop);
        backdrop.imp().child.replace(Some(child.clone().upcast()));
        backdrop
    }

    fn set_blurred(&self, blurred: bool) {
        use glib::subclass::prelude::ObjectSubclassIsExt;
        if self.imp().blurred.replace(blurred) != blurred {
            self.queue_draw();
        }
    }
}

pub(super) struct NativeModal(Weak<Window>);

impl Drop for NativeModal {
    fn drop(&mut self) {
        if let Some(state) = self.0.upgrade() {
            state.native_modals.set(state.native_modals.get() - 1);
            state.refresh_dialog_blur();
        }
    }
}

impl Window {
    pub(super) fn setup_dialog_backdrop(&self, window: &adw::ApplicationWindow) {
        let weak = self.weak.clone();
        window.connect_visible_dialog_notify(move |_| {
            if let Some(state) = weak.upgrade() {
                state.refresh_dialog_blur();
            }
        });
    }

    pub(super) fn refresh_dialog_blur(&self) {
        let modal = self.native_modals.get() != 0
            || self
                .window
                .upgrade()
                .is_some_and(|window| window.visible_dialog().is_some());
        self.dialog_backdrop
            .set_blurred(modal && self.data.borrow().blur_dialogs);
    }

    pub(super) fn native_modal(&self) -> NativeModal {
        self.native_modals.set(self.native_modals.get() + 1);
        self.refresh_dialog_blur();
        NativeModal(self.weak.clone())
    }

    pub(super) fn mount_operation(&self) -> gtk::MountOperation {
        let operation = gtk::MountOperation::new(self.window.upgrade().as_ref());
        let weak = self.weak.clone();
        let guard = std::cell::RefCell::new(None::<NativeModal>);
        operation.connect_is_showing_notify(move |operation| {
            if operation.is_showing() {
                if guard.borrow().is_none()
                    && let Some(state) = weak.upgrade()
                {
                    guard.replace(Some(state.native_modal()));
                }
            } else {
                guard.take();
            }
        });
        operation
    }
}

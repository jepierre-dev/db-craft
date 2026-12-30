//! Quitting on a Mac: Cmd+Q, the menu of the program, the Dock and logging out. All of them ask the
//! delegate of the application `applicationShouldTerminate:`. The one of winit does not answer it,
//! and then macOS ends the program without closing its window, which is where we would ask.
//!
//! winit 0.30 needs its own delegate there and panics with another one, so it is not replaced: its
//! class is changed for a subclass that only adds that answer, which winit still takes for its own.

use std::sync::{Arc, OnceLock};
use std::time::Instant;

use objc2::runtime::{AnyObject, ClassBuilder, Sel};
use objc2::{sel, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply};

use crate::app::QuitGate;

static GATE: OnceLock<Arc<QuitGate>> = OnceLock::new();

extern "C-unwind" fn should_terminate(
    _: &AnyObject,
    _: Sel,
    _: *mut AnyObject,
) -> NSApplicationTerminateReply {
    let may_quit = GATE.get().is_none_or(|gate| gate.may_quit(Instant::now()));
    if may_quit {
        return NSApplicationTerminateReply::TerminateNow;
    }
    // The question has to be seen, and Cmd+H hides the window.
    if let Some(main) = MainThreadMarker::new() {
        NSApplication::sharedApplication(main).unhide(None);
    }
    NSApplicationTerminateReply::TerminateCancel
}

/// Once the event loop exists, from its thread. Without it, quitting does not ask.
pub fn ask_before_quitting(gate: Arc<QuitGate>) {
    if !install(gate) {
        tracing::warn!("quitting from the system will not ask about unsaved work");
    }
}

fn install(gate: Arc<QuitGate>) -> bool {
    let Some(main) = MainThreadMarker::new() else {
        return false;
    };
    let Some(delegate) = NSApplication::sharedApplication(main).delegate() else {
        return false;
    };
    let delegate: &AnyObject = (*delegate).as_ref();
    let class = delegate.class();
    let selector = sel!(applicationShouldTerminate:);
    // A later winit may answer by itself.
    if class.instance_method(selector).is_some() || GATE.set(gate).is_err() {
        return false;
    }
    let Some(mut builder) = ClassBuilder::new(c"DbCraftApplicationDelegate", class) else {
        return false;
    };
    // SAFETY: AppKit calls it with one object and expects an `NSApplicationTerminateReply`.
    unsafe {
        builder.add_method(
            selector,
            should_terminate as extern "C-unwind" fn(_, _, _) -> _,
        );
    }
    let subclass = builder.register();
    // SAFETY: it is a subclass of the class it had, without new variables and without replacing any
    // method, and everything that uses the delegate runs in this same thread.
    unsafe { AnyObject::set_class(delegate, subclass) };
    true
}

//! macOS: what the notification library leaves out. Its delegate of the app's notification center
//! (`mac-notification-sys`) gets two methods changed here, before the first notification:
//!
//! - **A banner while PageLamp is in front, too** (`show_in_front`). macOS puts a notification of
//!   the app in front into Notification Center and shows no banner, unless the delegate asks for
//!   one. (Of two sent at once it still shows only the last one's.)
//! - **A click on a banner shows PageLamp's window** (`on_click`). The library takes note of the
//!   click and nothing happens: a PageLamp that waits in the menu bar would stay there.

use std::ffi::CStr;
use std::sync::OnceLock;

use objc2::ffi::class_addMethod;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::sel;

const DELEGATE: &CStr = c"NotificationCenterDelegate";

type ShouldPresent =
    unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject) -> Bool;
type DidActivate = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject);

unsafe extern "C-unwind" fn yes(
    _delegate: *mut AnyObject,
    _method: Sel,
    _center: *mut AnyObject,
    _notification: *mut AnyObject,
) -> Bool {
    Bool::YES
}

/// macOS looks for the method when it gets the delegate. Whether the class has it now.
pub fn show_in_front() -> bool {
    let Some(class) = AnyClass::get(DELEGATE) else {
        return false;
    };
    let method = sel!(userNotificationCenter:shouldPresentNotification:);
    if class.instance_method(method).is_none() {
        // BOOL (self, _cmd, object, object).
        let types = if cfg!(target_arch = "aarch64") {
            c"B@:@@"
        } else {
            c"c@:@@"
        };
        // SAFETY: the class is registered for the life of the program. The function has the
        // signature of `-userNotificationCenter:shouldPresentNotification:`, which `types` says,
        // and reads none of its arguments.
        unsafe {
            let yes = std::mem::transmute::<ShouldPresent, Imp>(yes);
            class_addMethod(
                std::ptr::from_ref(class).cast_mut(),
                method,
                yes,
                types.as_ptr(),
            );
        }
    }
    class.instance_method(method).is_some()
}

/// The library's own method, which `clicked` stands in for.
static LIBRARYS: OnceLock<DidActivate> = OnceLock::new();
static ON_CLICK: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

unsafe extern "C-unwind" fn clicked(
    delegate: *mut AnyObject,
    method: Sel,
    center: *mut AnyObject,
    notification: *mut AnyObject,
) {
    if let Some(librarys) = LIBRARYS.get() {
        // SAFETY: the method this one replaced, with the arguments macOS gave.
        unsafe { librarys(delegate, method, center, notification) };
    }
    if let Some(on_click) = ON_CLICK.get() {
        on_click();
    }
}

/// `run` at every click on a notification of PageLamp, on the main thread and inside macOS's call:
/// it must not panic. Once per program. Whether clicks are heard now.
pub fn on_click(run: impl Fn() + Send + Sync + 'static) -> bool {
    let method = sel!(userNotificationCenter:didActivateNotification:);
    let Some(method) = AnyClass::get(DELEGATE).and_then(|class| class.instance_method(method))
    else {
        return false;
    };
    if ON_CLICK.set(Box::new(run)).is_err() {
        return true;
    }
    // SAFETY: both functions have the signature of
    // `-userNotificationCenter:didActivateNotification:` (no result, two objects); `clicked`
    // passes on what it gets. The library's method is stored before `clicked` can be called.
    unsafe {
        let librarys = std::mem::transmute::<Imp, DidActivate>(method.implementation());
        let _ = LIBRARYS.set(librarys);
        method.set_implementation(std::mem::transmute::<DidActivate, Imp>(clicked));
    }
    true
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use objc2::msg_send;
    use objc2::rc::Retained;

    use super::*;

    /// The delegate as the library makes it, asked as macOS asks it. Nothing is shown.
    fn delegate() -> Retained<AnyObject> {
        let class = AnyClass::get(DELEGATE).unwrap();
        // SAFETY: `+new` of an NSObject.
        unsafe { msg_send![class, new] }
    }

    #[test]
    fn the_librarys_delegate_asks_for_a_banner_in_front() {
        assert!(show_in_front());
        assert!(show_in_front(), "a second time changes nothing");
        let none: *mut AnyObject = std::ptr::null_mut();
        // SAFETY: the method takes two objects and returns a BOOL.
        let asks: bool = unsafe {
            msg_send![&delegate(), userNotificationCenter: none, shouldPresentNotification: none]
        };
        assert!(asks);
    }

    #[test]
    fn a_click_reaches_the_library_and_then_us() {
        static CLICKS: AtomicUsize = AtomicUsize::new(0);
        assert!(on_click(|| {
            CLICKS.fetch_add(1, Ordering::SeqCst);
        }));
        assert!(on_click(|| panic!("only the first one counts")));
        let none: *mut AnyObject = std::ptr::null_mut();
        // SAFETY: the method takes two objects; the library's does nothing about a notification it
        // doesn't know.
        unsafe {
            let _: () = msg_send![
                &delegate(),
                userNotificationCenter: none,
                didActivateNotification: none
            ];
        }
        assert_eq!(CLICKS.load(Ordering::SeqCst), 1);
        assert!(LIBRARYS.get().is_some(), "the library's own goes on");
    }
}

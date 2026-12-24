//! macOS: a banner while PageLamp is in front, too.
//!
//! macOS puts a notification of the app in front into Notification Center and shows no banner,
//! unless the delegate of the app's notification center asks for one. Nobody would see the
//! reminder then, and PageLamp counts it as shown. The delegate is `mac-notification-sys`'s and
//! doesn't ask; the method is added to its class here.

use std::ffi::CStr;

use objc2::ffi::class_addMethod;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::sel;

const DELEGATE: &CStr = c"NotificationCenterDelegate";

type ShouldPresent =
    unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject) -> Bool;

unsafe extern "C-unwind" fn yes(
    _delegate: *mut AnyObject,
    _method: Sel,
    _center: *mut AnyObject,
    _notification: *mut AnyObject,
) -> Bool {
    Bool::YES
}

/// Before the first notification: macOS looks for the method when it gets the delegate. Whether
/// the class has it now.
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

#[cfg(test)]
mod tests {
    use objc2::msg_send;
    use objc2::rc::Retained;

    use super::*;

    /// The delegate as the library makes it, asked as macOS asks it. Nothing is shown.
    #[test]
    fn the_librarys_delegate_asks_for_a_banner_in_front() {
        assert!(show_in_front());
        assert!(show_in_front(), "a second time changes nothing");
        let class = AnyClass::get(DELEGATE).unwrap();
        let none: *mut AnyObject = std::ptr::null_mut();
        // SAFETY: `+new` of an NSObject; the method takes two objects and returns a BOOL.
        let asks: bool = unsafe {
            let delegate: Retained<AnyObject> = msg_send![class, new];
            msg_send![&delegate, userNotificationCenter: none, shouldPresentNotification: none]
        };
        assert!(asks);
    }
}

//! The macOS calls. The only module with unsafe code.
#![allow(unsafe_code)]

mod app;

use std::ptr::NonNull;

use objc2_application_services::{
    AXCopyMultipleAttributeOptions, AXError, AXIsProcessTrusted, AXIsProcessTrustedWithOptions,
    AXUIElement, AXValue, AXValueType,
};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGSize,
};
use objc2_core_graphics::{
    CGEvent, CGEventTapLocation, CGEventType, CGMouseButton, CGWarpMouseCursorPosition,
};

pub use app::{RunningApp, running_app};

/// One node of another app's accessibility tree. Two elements are equal when they are the same
/// node.
#[derive(Clone)]
pub struct Element(CFRetained<AXUIElement>);

impl PartialEq for Element {
    fn eq(&self, other: &Self) -> bool {
        *self.0 == *other.0
    }
}

// A busy Slack would otherwise block each read for the 6 s default, and a walk reads thousands.
const MESSAGING_TIMEOUT_S: f32 = 0.5;

/// The node is gone, or the app stopped answering. Both mean "look again".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AxFailure(pub i32);

impl From<AXError> for AxFailure {
    fn from(error: AXError) -> Self {
        Self(error.0)
    }
}

impl AxFailure {
    #[must_use]
    pub fn is_gone(self) -> bool {
        self.0 == AXError::InvalidUIElement.0
    }

    /// The app did not answer in time. The rest of a walk would wait as long for each read.
    #[must_use]
    pub fn is_busy(self) -> bool {
        self.0 == AXError::CannotComplete.0
    }
}

/// One attribute of a batched read. An attribute the element lacks is `Missing`.
#[derive(Clone)]
pub enum AttributeValue {
    Missing,
    Text(String),
    Flag(bool),
    Number(f64),
    Element(Element),
    /// An array: its elements, and its strings, such as `AXDOMClassList`.
    List {
        elements: Vec<Element>,
        texts: Vec<String>,
    },
    /// A value of another type, such as a point or a range.
    Other,
}

impl AttributeValue {
    fn of(value: CFRetained<CFType>) -> Self {
        let value = match value.downcast::<CFString>() {
            Ok(text) => return Self::Text(text.to_string()),
            Err(value) => value,
        };
        let value = match value.downcast::<CFBoolean>() {
            Ok(flag) => return Self::Flag(flag.as_bool()),
            Err(value) => value,
        };
        let value = match value.downcast::<CFNumber>() {
            Ok(number) => return number.as_f64().map_or(Self::Other, Self::Number),
            Err(value) => value,
        };
        let value = match value.downcast::<AXUIElement>() {
            Ok(element) => return Self::Element(Element(element)),
            Err(value) => value,
        };
        match value.downcast::<CFArray>() {
            Ok(array) => {
                let items = items_of(&array);
                Self::List {
                    elements: items
                        .iter()
                        .filter_map(|item| item.clone().downcast::<AXUIElement>().ok())
                        .map(Element)
                        .collect(),
                    texts: items
                        .into_iter()
                        .filter_map(|item| item.downcast::<CFString>().ok())
                        .map(|text| text.to_string())
                        .collect(),
                }
            }
            // An attribute the element lacks comes back as an AXValue that wraps the error.
            Err(_) => Self::Other,
        }
    }
}

fn items_of(array: &CFArray) -> Vec<CFRetained<CFType>> {
    // SAFETY: every CFArray holds CF objects.
    let array: &CFArray<CFType> = unsafe { array.cast_unchecked() };
    array.to_vec()
}

impl Element {
    #[must_use]
    pub fn application(pid: i32) -> Self {
        // SAFETY: any pid is accepted; an unknown one gives an element whose reads fail.
        let app = unsafe { AXUIElement::new_application(pid) };
        // SAFETY: the timeout is positive. Elements read through `app` inherit it.
        let _ = unsafe { app.set_messaging_timeout(MESSAGING_TIMEOUT_S) };
        Self(app)
    }

    fn attribute(&self, name: &str) -> Result<CFRetained<CFType>, AxFailure> {
        let name = CFString::from_str(name);
        let mut value: *const CFType = std::ptr::null();
        // SAFETY: `value` is a valid out pointer; on success it holds a +1 reference we own.
        let status = unsafe {
            self.0
                .copy_attribute_value(&name, NonNull::from(&mut value))
        };
        if status != AXError::Success {
            return Err(status.into());
        }
        let value = NonNull::new(value.cast_mut()).ok_or(AxFailure(AXError::NoValue.0))?;
        // SAFETY: the copy rule hands us ownership of the reference.
        Ok(unsafe { CFRetained::from_raw(value) })
    }

    /// Reads every attribute in `names` in one message to the app, in their order. A walk that
    /// reads one attribute per message waits on the app once per attribute.
    ///
    /// # Errors
    /// The element is gone or the app did not answer.
    pub fn read(&self, names: &[&str]) -> Result<Vec<AttributeValue>, AxFailure> {
        let names: Vec<CFRetained<CFString>> =
            names.iter().map(|name| CFString::from_str(name)).collect();
        let names = CFArray::from_retained_objects(&names);
        let mut values: *const CFArray = std::ptr::null();
        // SAFETY: `names` is a CFArray of CFStrings and `values` a valid out pointer; on
        // success it holds a +1 reference we own.
        let status = unsafe {
            self.0.copy_multiple_attribute_values(
                names.as_opaque(),
                AXCopyMultipleAttributeOptions::empty(),
                NonNull::from(&mut values),
            )
        };
        if status != AXError::Success {
            return Err(status.into());
        }
        let values = NonNull::new(values.cast_mut()).ok_or(AxFailure(AXError::NoValue.0))?;
        // SAFETY: the copy rule hands us ownership of the reference.
        let values: CFRetained<CFArray> = unsafe { CFRetained::from_raw(values) };
        Ok(items_of(&values)
            .into_iter()
            .map(AttributeValue::of)
            .collect())
    }

    /// The window server's id of a window element, which `ScreenCaptureKit` lists windows by.
    /// Accessibility has no public call for it; every window recorder uses this private one.
    #[must_use]
    pub fn window_id(&self) -> Option<u32> {
        let mut window_id = 0_u32;
        // SAFETY: the element is a live AXUIElement and `window_id` a valid out pointer. The
        // call reads the element and writes the id only.
        let status = unsafe { _AXUIElementGetWindow(&self.0, &raw mut window_id) };
        (status == AXError::Success.0 && window_id != 0).then_some(window_id)
    }

    #[must_use]
    pub fn string(&self, name: &str) -> Option<String> {
        let value = self.attribute(name).ok()?;
        value
            .downcast::<CFString>()
            .ok()
            .map(|text| text.to_string())
    }

    /// An attribute that holds one element, such as `AXMainWindow` or `AXExtrasMenuBar`.
    #[must_use]
    pub fn element(&self, name: &str) -> Option<Element> {
        let value = self.attribute(name).ok()?;
        value.downcast::<AXUIElement>().ok().map(Element)
    }

    #[must_use]
    pub fn role(&self) -> Option<String> {
        self.string("AXRole")
    }

    #[must_use]
    pub fn title(&self) -> Option<String> {
        self.string("AXTitle")
    }

    #[must_use]
    pub fn description(&self) -> Option<String> {
        self.string("AXDescription")
    }

    #[must_use]
    pub fn value_text(&self) -> Option<String> {
        self.string("AXValue")
    }

    /// The DOM id Electron exposes, such as `huddle-grid-gridcell-self_U0123ABCDEF`.
    #[must_use]
    pub fn dom_id(&self) -> Option<String> {
        self.string("AXDOMIdentifier")
    }

    /// The DOM classes Electron exposes.
    #[must_use]
    pub fn classes(&self) -> Vec<String> {
        match self.attribute("AXDOMClassList").map(AttributeValue::of) {
            Ok(AttributeValue::List { texts, .. }) => texts,
            Ok(
                AttributeValue::Missing
                | AttributeValue::Text(_)
                | AttributeValue::Flag(_)
                | AttributeValue::Number(_)
                | AttributeValue::Element(_)
                | AttributeValue::Other,
            )
            | Err(_) => Vec::new(),
        }
    }

    #[must_use]
    pub fn has_class(&self, class: &str) -> bool {
        self.classes().iter().any(|known| known == class)
    }

    /// # Errors
    /// The element is gone or the app did not answer.
    pub fn children(&self) -> Result<Vec<Element>, AxFailure> {
        self.elements("AXChildren")
    }

    /// # Errors
    /// The app is gone or did not answer.
    pub fn windows(&self) -> Result<Vec<Element>, AxFailure> {
        self.elements("AXWindows")
    }

    fn elements(&self, name: &str) -> Result<Vec<Element>, AxFailure> {
        match AttributeValue::of(self.attribute(name)?) {
            AttributeValue::List { elements, .. } => Ok(elements),
            AttributeValue::Missing
            | AttributeValue::Text(_)
            | AttributeValue::Flag(_)
            | AttributeValue::Number(_)
            | AttributeValue::Element(_)
            | AttributeValue::Other => Err(AxFailure(AXError::IllegalArgument.0)),
        }
    }

    /// Asks an Electron app to build its accessibility tree. Electron builds it only for a client
    /// that sets this, and the first read after it can still be empty.
    pub fn enable_manual_accessibility(&self) {
        let name = CFString::from_str("AXManualAccessibility");
        // SAFETY: both arguments are valid CF objects.
        let _ = unsafe { self.0.set_attribute_value(&name, CFBoolean::new(true)) };
    }

    /// # Errors
    /// The element is gone, has no press action, or the app did not answer.
    pub fn press(&self) -> Result<(), AxFailure> {
        self.perform("AXPress")
    }

    /// Clicks the middle of the element with a real left mouse click, then puts the pointer back.
    /// For controls that open on mouse events and ignore `AXPress`, such as a status item
    /// whose app opens its menu on mouse-up.
    ///
    /// # Errors
    /// The element is gone, has no frame, or the app did not answer.
    pub fn click(&self) -> Result<(), AxFailure> {
        let origin: CGPoint = self.ax_value("AXPosition", AXValueType::CGPoint)?;
        let size: CGSize = self.ax_value("AXSize", AXValueType::CGSize)?;
        let target = CGPoint::new(origin.x + size.width / 2.0, origin.y + size.height / 2.0);
        let pointer_was = CGEvent::location(CGEvent::new(None).as_deref());
        for kind in [CGEventType::LeftMouseDown, CGEventType::LeftMouseUp] {
            let event = CGEvent::new_mouse_event(None, kind, target, CGMouseButton::Left);
            CGEvent::post(CGEventTapLocation::HIDEventTap, event.as_deref());
        }
        // Moving the pointer back is cosmetic, so a refusal is not an error.
        let _ = CGWarpMouseCursorPosition(pointer_was);
        Ok(())
    }

    fn ax_value<T: Default>(&self, name: &str, kind: AXValueType) -> Result<T, AxFailure> {
        let value = self
            .attribute(name)?
            .downcast::<AXValue>()
            .map_err(|_| AxFailure(AXError::NoValue.0))?;
        let mut decoded = T::default();
        // SAFETY: `kind` names the C type of `T` (CGPoint or CGSize), so the copy fits.
        let is_decoded = unsafe { value.value(kind, NonNull::from(&mut decoded).cast()) };
        if is_decoded {
            Ok(decoded)
        } else {
            Err(AxFailure(AXError::NoValue.0))
        }
    }

    /// Performs an accessibility action, such as `AXPress`, `AXCancel` or `AXShowMenu`.
    ///
    /// # Errors
    /// The element is gone, lacks the action, or the app did not answer.
    pub fn perform(&self, action: &str) -> Result<(), AxFailure> {
        let action = CFString::from_str(action);
        // SAFETY: the action name is a valid CFString.
        let status = unsafe { self.0.perform_action(&action) };
        if status == AXError::Success {
            Ok(())
        } else {
            Err(status.into())
        }
    }
}

/// Whether the user granted this process, or the app that started it, the Accessibility
/// permission.
#[must_use]
pub fn is_trusted() -> bool {
    // SAFETY: no arguments.
    unsafe { AXIsProcessTrusted() }
}

/// Shows the system prompt that sends the user to the Accessibility settings. It returns at once.
pub fn ask_for_trust() {
    let key = CFString::from_str("AXTrustedCheckOptionPrompt");
    let options =
        CFDictionary::<CFString, CFBoolean>::from_slices(&[&key], &[CFBoolean::new(true)]);
    // SAFETY: the dictionary maps the documented key to a CFBoolean.
    let _ = unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) };
}

unsafe extern "C" {
    /// Private in `HIServices` since macOS 10.x; Loom, OBS and Hammerspoon call it.
    fn _AXUIElementGetWindow(element: &AXUIElement, window_id: *mut u32) -> i32;
}

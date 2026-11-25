//! The macOS calls. The only module with unsafe code.
#![allow(
    unsafe_code,
    reason = "the accessibility and Core Foundation calls have no safe binding"
)]

mod app;

use std::ptr::NonNull;

use objc2_application_services::{
    AXCopyMultipleAttributeOptions, AXError, AXIsProcessTrusted, AXIsProcessTrustedWithOptions,
    AXUIElement,
};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType,
};

pub use app::{RunningApp, running_app, running_app_at};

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

/// Why an accessibility call failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxFailure {
    /// The element is gone: its window closed or the app quit. Look again from the app.
    Gone,
    /// The app did not answer within the messaging timeout. The rest of a walk would wait as
    /// long for each read.
    Busy,
    /// The attribute has no value, or a value of another type than the call reads.
    NoValue,
    /// Any other `AXError`, by its code.
    Refused(i32),
}

impl From<AXError> for AxFailure {
    fn from(error: AXError) -> Self {
        if error == AXError::InvalidUIElement {
            Self::Gone
        } else if error == AXError::CannotComplete {
            Self::Busy
        } else if error == AXError::NoValue {
            Self::NoValue
        } else {
            Self::Refused(error.0)
        }
    }
}

impl AxFailure {
    /// The `AXError` code, for logs.
    #[must_use]
    pub const fn code(self) -> i32 {
        match self {
            Self::Gone => AXError::InvalidUIElement.0,
            Self::Busy => AXError::CannotComplete.0,
            Self::NoValue => AXError::NoValue.0,
            Self::Refused(code) => code,
        }
    }
}

/// One attribute of a batched read.
#[derive(Clone)]
pub enum AttributeValue {
    Text(String),
    Flag(bool),
    Number(f64),
    Element(Element),
    /// An array: its elements, and its strings, such as `AXDOMClassList`.
    List {
        elements: Vec<Element>,
        texts: Vec<String>,
    },
    /// A value of another type, such as a point or a range, or an attribute the element lacks.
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
    /// The app with `pid`, with the short messaging timeout set for every element read
    /// through it.
    ///
    /// # Errors
    /// The app refused the timeout, so each read could wait the 6 s default.
    pub fn application(pid: i32) -> Result<Self, AxFailure> {
        // SAFETY: any pid is accepted; an unknown one gives an element whose reads fail.
        let app = unsafe { AXUIElement::new_application(pid) };
        // SAFETY: the timeout is positive. Elements read through `app` inherit it.
        let status = unsafe { app.set_messaging_timeout(MESSAGING_TIMEOUT_S) };
        if status == AXError::Success {
            Ok(Self(app))
        } else {
            Err(status.into())
        }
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
        let value = NonNull::new(value.cast_mut()).ok_or(AxFailure::NoValue)?;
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
        let values = NonNull::new(values.cast_mut()).ok_or(AxFailure::NoValue)?;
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

    fn string(&self, name: &str) -> Option<String> {
        let value = self.attribute(name).ok()?;
        value
            .downcast::<CFString>()
            .ok()
            .map(|text| text.to_string())
    }

    /// An attribute that holds one element, such as `AXMainWindow` or `AXExtrasMenuBar`, or
    /// `None` when the element has no such attribute value.
    ///
    /// # Errors
    /// The element is gone or the app did not answer.
    pub fn element(&self, name: &str) -> Result<Option<Element>, AxFailure> {
        match self.attribute(name) {
            Ok(value) => Ok(value.downcast::<AXUIElement>().ok().map(Element)),
            Err(AxFailure::NoValue) => Ok(None),
            Err(failure @ (AxFailure::Gone | AxFailure::Busy | AxFailure::Refused(_))) => {
                Err(failure)
            }
        }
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
                AttributeValue::Text(_)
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
            AttributeValue::Text(_)
            | AttributeValue::Flag(_)
            | AttributeValue::Number(_)
            | AttributeValue::Element(_)
            | AttributeValue::Other => Err(AxFailure::NoValue),
        }
    }

    /// Asks an Electron app to build its accessibility tree. Electron builds it only for a client
    /// that sets this, and the first read after it can still be empty.
    ///
    /// # Errors
    /// The app refused the attribute: an app that is not Electron does, and needs no request.
    pub fn enable_manual_accessibility(&self) -> Result<(), AxFailure> {
        let name = CFString::from_str("AXManualAccessibility");
        // SAFETY: both arguments are valid CF objects.
        let status = unsafe { self.0.set_attribute_value(&name, CFBoolean::new(true)) };
        if status == AXError::Success {
            Ok(())
        } else {
            Err(status.into())
        }
    }

    /// # Errors
    /// The element is gone, has no press action, or the app did not answer.
    pub fn press(&self) -> Result<(), AxFailure> {
        self.perform("AXPress")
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

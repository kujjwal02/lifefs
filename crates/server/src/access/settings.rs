//! The settings rows of the route table: the notes folder, the summary runner's health, the
//! owner's settings a new user needs for summarised notes and Drive copies, and the API keys.
//! Their own table keeps [`super::ApiRoute`]'s matches short.

use lifefs_core::TokenScope;

use super::DEVICE_OR_READER;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsRoute {
    GetNotes,
    PutNotes,
    AgentsHealth,
    GetOwnerSettings,
    ChangeOwnerSetting,
    GetApiKeys,
    SetApiKey,
    ClearApiKey,
}

impl SettingsRoute {
    pub(super) const fn method(self) -> &'static str {
        match self {
            Self::GetNotes | Self::AgentsHealth | Self::GetOwnerSettings | Self::GetApiKeys => {
                "GET"
            }
            Self::ChangeOwnerSetting => "PATCH",
            Self::PutNotes | Self::SetApiKey => "PUT",
            Self::ClearApiKey => "DELETE",
        }
    }

    pub(super) const fn template(self) -> &'static str {
        match self {
            Self::GetNotes | Self::PutNotes => "/settings/notes",
            Self::AgentsHealth => "/agents/health",
            Self::GetOwnerSettings | Self::ChangeOwnerSetting => "/settings",
            Self::GetApiKeys => "/settings/api-keys",
            Self::SetApiKey | Self::ClearApiKey => "/settings/api-keys/{api_key}",
        }
    }

    pub(super) const fn accepts(self) -> &'static [TokenScope] {
        match self {
            Self::GetNotes | Self::AgentsHealth => DEVICE_OR_READER,
            // The notes folder, the owner's name, the model that reads every call, and keys the
            // owner pays for: the owner's device and admin, never an agent or the main window.
            Self::PutNotes
            | Self::GetOwnerSettings
            | Self::ChangeOwnerSetting
            | Self::GetApiKeys
            | Self::SetApiKey
            | Self::ClearApiKey => &[TokenScope::Device],
        }
    }
}

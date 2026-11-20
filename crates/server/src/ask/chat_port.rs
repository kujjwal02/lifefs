//! What Ask needs from chat storage, and nothing more. [`super::postgres_chats`] implements it
//! over `lifefs_store`'s chats; plain data types come from `lifefs-store` as they are.

use lifefs_core::{ChatId, ChatTurnEvent, MeetingId, TokenId};
pub use lifefs_store::{
    ChatDeletion, ChatListScope, ChatOwner, ChatStep, ChatStepKind, ChatSummary, ChatTurnChange,
    EndedTurn, NewChatStep,
};

use crate::store_port::StoreError;

#[async_trait::async_trait]
pub trait ChatStore: Send + Sync + 'static {
    async fn create_chat(&self, owner: TokenId) -> Result<ChatId, StoreError>;

    /// `None` when no such chat exists.
    async fn chat_owner(&self, chat: ChatId) -> Result<Option<ChatOwner>, StoreError>;

    async fn list_chats(&self, scope: ChatListScope) -> Result<Vec<ChatSummary>, StoreError>;

    async fn delete_chat(&self, chat: ChatId) -> Result<ChatDeletion, StoreError>;

    /// Steps the chat's turn through `lifefs_core::chat_step`, under a row lock.
    async fn apply_turn_event(
        &self,
        chat: ChatId,
        event: ChatTurnEvent,
    ) -> Result<ChatTurnChange, StoreError>;

    async fn turn(&self, chat: ChatId) -> Result<Option<lifefs_core::ChatTurn>, StoreError>;

    async fn append_step(&self, chat: ChatId, step: NewChatStep<'_>) -> Result<i64, StoreError>;

    /// In seq order, without the steps that name a deleted meeting.
    async fn steps(&self, chat: ChatId) -> Result<Vec<ChatStep>, StoreError>;

    /// The meetings the chat's readable steps copy text from.
    async fn meetings(&self, chat: ChatId) -> Result<Vec<MeetingId>, StoreError>;

    /// Ends the turns a server stop left open.
    async fn end_interrupted_turns(&self) -> Result<Vec<EndedTurn>, StoreError>;
}

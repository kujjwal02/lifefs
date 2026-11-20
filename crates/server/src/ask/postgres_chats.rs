//! [`ChatStore`] over `lifefs_store`'s chats.

use lifefs_core::{ChatId, ChatTurn, ChatTurnEvent, MeetingId, TokenId};
use lifefs_store::Store;

use super::chat_port::{
    ChatDeletion, ChatListScope, ChatOwner, ChatStep, ChatStore, ChatSummary, ChatTurnChange,
    EndedTurn, NewChatStep,
};
use crate::store_port::StoreError;

#[async_trait::async_trait]
impl ChatStore for Store {
    async fn create_chat(&self, owner: TokenId) -> Result<ChatId, StoreError> {
        Ok(Self::create_chat(self, owner).await?)
    }

    async fn chat_owner(&self, chat: ChatId) -> Result<Option<ChatOwner>, StoreError> {
        Ok(Self::chat_owner(self, chat).await?)
    }

    async fn list_chats(&self, scope: ChatListScope) -> Result<Vec<ChatSummary>, StoreError> {
        Ok(Self::list_chats(self, scope).await?)
    }

    async fn delete_chat(&self, chat: ChatId) -> Result<ChatDeletion, StoreError> {
        Ok(Self::delete_chat(self, chat).await?)
    }

    async fn apply_turn_event(
        &self,
        chat: ChatId,
        event: ChatTurnEvent,
    ) -> Result<ChatTurnChange, StoreError> {
        Ok(self.apply_chat_turn_event(chat, event).await?)
    }

    async fn turn(&self, chat: ChatId) -> Result<Option<ChatTurn>, StoreError> {
        Ok(self.chat_turn(chat).await?)
    }

    async fn append_step(&self, chat: ChatId, step: NewChatStep<'_>) -> Result<i64, StoreError> {
        Ok(self.append_chat_step(chat, step).await?)
    }

    async fn steps(&self, chat: ChatId) -> Result<Vec<ChatStep>, StoreError> {
        Ok(self.chat_steps(chat).await?)
    }

    async fn meetings(&self, chat: ChatId) -> Result<Vec<MeetingId>, StoreError> {
        Ok(self.chat_meetings(chat).await?)
    }

    async fn end_interrupted_turns(&self) -> Result<Vec<EndedTurn>, StoreError> {
        Ok(self.end_interrupted_chat_turns().await?)
    }
}

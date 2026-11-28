pub mod prompt_assist;
mod prompts;
mod service;
pub mod spec_review;
mod store;
pub mod suggest;
pub mod tools;
mod vision;

pub use prompts::{
    inspect_shipped_templates, PromptStatus, PromptTemplate, PromptTemplateState, PromptTemplates,
    DEFAULT_SYSTEM_PROMPT, SYSTEM_PROMPT_TEMPLATE,
};
pub use service::{
    AssistantConfirmationDecision, AssistantConfirmationPreview, AssistantStream,
    ConversationService,
};
pub use spec_review::{SpecReview, SpecReviewItem, SpecVerdict};
pub use store::{
    AssistantAttachment, AssistantConversation, AssistantConversationDetail,
    AssistantConversationListQuery, AssistantConversationPage, AssistantMessage,
    AssistantMessageRole, AssistantMessageStatus, AssistantToolAuditRecord,
    AssistantToolConfirmation, AssistantToolConfirmationStatus, ConversationStore,
    NewAssistantConfirmation, NewAssistantConversation, NewAssistantMessage, NewAssistantToolAudit,
};
pub use vision::{OutputAnnotation, VisionReviewService};

#[cfg(test)]
mod tests;

//! A provider that plays answers written in advance. Used by the tests, and by
//! anyone who wants to try the service without a key.

use super::{ChatRequest, ChatResponse, Provider, ProviderError};
use async_trait::async_trait;
use std::collections::VecDeque;
use std::sync::Mutex;
use tokio::sync::mpsc::UnboundedSender;

#[derive(Default)]
pub struct Scripted {
    answers: Mutex<VecDeque<ChatResponse>>,
    pub requests: Mutex<Vec<ChatRequest>>,
}

impl Scripted {
    pub fn new(answers: Vec<ChatResponse>) -> Self {
        Self { answers: Mutex::new(answers.into()), requests: Mutex::new(Vec::new()) }
    }
}

#[async_trait]
impl Provider for Scripted {
    async fn chat(
        &self,
        request: ChatRequest,
        deltas: Option<UnboundedSender<String>>,
    ) -> Result<ChatResponse, ProviderError> {
        self.requests.lock().unwrap().push(request);
        let answer = self
            .answers
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| ProviderError::Protocol("the script has no answer left".into()))?;
        if let Some(deltas) = deltas {
            if !answer.content.is_empty() {
                let _ = deltas.send(answer.content.clone());
            }
        }
        Ok(answer)
    }
}

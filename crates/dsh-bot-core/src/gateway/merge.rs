use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::task::JoinHandle;

#[derive(Debug, Clone)]
pub struct MergedSubmission<T> {
    pub chat_key: String,
    pub text: String,
    pub last_meta: T,
    pub items: Vec<T>,
}

struct PendingBatch<T> {
    texts: Vec<String>,
    items: Vec<T>,
    last_meta: T,
    timer: Option<JoinHandle<()>>,
}

/// Debounces rapid mobile messages per `chatKey` so multi-bubble thoughts reach DSH as one turn.
pub struct ChatMessageMerger<T: Clone + Send + 'static> {
    batches: Arc<Mutex<HashMap<String, PendingBatch<T>>>>,
    timeout_fn: Arc<dyn Fn() -> Duration + Send + Sync>,
    on_flush: Arc<dyn Fn(MergedSubmission<T>) + Send + Sync>,
}

impl<T: Clone + Send + 'static> ChatMessageMerger<T> {
    pub fn new(
        timeout_fn: impl Fn() -> Duration + Send + Sync + 'static,
        on_flush: impl Fn(MergedSubmission<T>) + Send + Sync + 'static,
    ) -> Self {
        Self {
            batches: Arc::new(Mutex::new(HashMap::new())),
            timeout_fn: Arc::new(timeout_fn),
            on_flush: Arc::new(on_flush),
        }
    }

    pub fn push(&self, chat_key: String, text: String, meta: T, immediate: bool) {
        let delay = (self.timeout_fn)();
        let mut map = self.batches.lock().unwrap();

        let entry = map.entry(chat_key.clone()).or_insert_with(|| PendingBatch {
            texts: Vec::new(),
            items: Vec::new(),
            last_meta: meta.clone(),
            timer: None,
        });

        if let Some(old) = entry.timer.take() {
            old.abort();
        }
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            entry.texts.push(trimmed.to_string());
        }
        entry.items.push(meta.clone());
        entry.last_meta = meta;

        if immediate || delay.is_zero() {
            if let Some(batch) = map.remove(&chat_key) {
                drop(map);
                (self.on_flush)(MergedSubmission {
                    chat_key,
                    text: batch.texts.join("\n"),
                    last_meta: batch.last_meta,
                    items: batch.items,
                });
            }
            return;
        }

        let batches = self.batches.clone();
        let on_flush = self.on_flush.clone();
        let key = chat_key.clone();
        let handle = tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let removed = {
                let mut m = batches.lock().unwrap();
                m.remove(&key)
            };
            if let Some(batch) = removed {
                on_flush(MergedSubmission {
                    chat_key: key,
                    text: batch.texts.join("\n"),
                    last_meta: batch.last_meta,
                    items: batch.items,
                });
            }
        });
        entry.timer = Some(handle);
    }

    pub fn clear_all(&self) {
        let mut map = self.batches.lock().unwrap();
        for (_, mut batch) in map.drain() {
            if let Some(t) = batch.timer.take() {
                t.abort();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn merges_rapid_messages_and_flushes_once() {
        let results = Arc::new(Mutex::new(Vec::<String>::new()));
        let count = Arc::new(AtomicUsize::new(0));
        let r2 = results.clone();
        let c2 = count.clone();

        let merger = ChatMessageMerger::new(
            || Duration::from_millis(60),
            move |sub: MergedSubmission<u32>| {
                c2.fetch_add(1, Ordering::SeqCst);
                r2.lock().unwrap().push(sub.text);
            },
        );

        merger.push("c1".into(), "第一句".into(), 1, false);
        merger.push("c1".into(), "第二句".into(), 2, false);
        tokio::time::sleep(Duration::from_millis(150)).await;

        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(results.lock().unwrap()[0], "第一句\n第二句");
    }
}

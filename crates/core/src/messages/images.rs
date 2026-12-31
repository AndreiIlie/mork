//! A message's images: the operator's and the orchestrators' alone, since none leaves a container.

use mork_types::reply::Reply;

/// A reply carries no images: its seat's files stay in its container.
pub fn reply_allowed(reply: &Reply) -> Result<(), String> {
    if reply.hand.images.is_empty() && reply.messages.iter().all(|m| m.images.is_empty()) {
        return Ok(());
    }
    Err("images don't leave a container: leave every `images` empty and describe what they show".into())
}

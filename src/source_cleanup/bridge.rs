//! An opt-in, one-export channel. The browser host only relays bounded frames.
//! It cannot select a path, retrieve HTML, mint an approval or initiate a cleanup.
use super::*;
use serde_json::Value;
use std::sync::{Arc, Mutex, MutexGuard};

#[cfg(target_os = "macos")]
pub(super) mod macos;
#[cfg(target_os = "macos")]
pub use macos::relay;

#[derive(Default)]
struct Exchange {
    paired: bool,
    ready: Option<Value>,
    confirmation: Option<Value>,
    receipt: Option<Value>,
    closed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Status {
    Listening,
    Paired,
    Pending,
    Closed,
    Complete,
}

pub(crate) struct Link {
    exchange: Arc<Mutex<Exchange>>,
    #[cfg(target_os = "macos")]
    _session: macos::Session,
}

impl Link {
    fn state(&self) -> Result<MutexGuard<'_, Exchange>> {
        self.exchange
            .lock()
            .map_err(|_| anyhow::anyhow!("Connection unavailable"))
    }
    pub fn status(&self) -> Status {
        let Ok(s) = self.state() else {
            return Status::Closed;
        };
        if s.receipt.is_some() {
            Status::Complete
        } else if s.closed {
            Status::Closed
        } else if s.ready.is_some() {
            Status::Pending
        } else if s.paired {
            Status::Paired
        } else {
            Status::Listening
        }
    }

    pub(super) fn marker(&self, name: &str) -> Result<Value> {
        let s = self.state()?;
        match name {
            "ready.json" if !s.closed => s.ready.clone(),
            "confirm.json" => s.confirmation.clone(),
            "done.json" => s.receipt.clone(),
            _ => None,
        }
        .context("No message for this step")
    }

    pub(super) fn confirm(&self, reply: Value) -> Result<()> {
        let mut s = self.state()?;
        ensure!(
            !s.closed && s.confirmation.is_none() && s.ready.is_some(),
            "Approval no longer active"
        );
        let mut echo = reply.clone();
        echo.as_object_mut()
            .context("Missing confirmation")?
            .remove("app_proof");
        ensure!(
            Some(&echo) == s.ready.as_ref()
                && echo["expires"]
                    .as_i64()
                    .is_some_and(|n| n > chrono::Utc::now().timestamp_millis()),
            "Approval changed or expired"
        );
        s.confirmation = Some(reply);
        Ok(())
    }
}

impl Request {
    pub fn connect(&mut self, doc: &ReviewDocument, audit: &ReviewAudit) -> Result<()> {
        ensure!(
            self.supports_direct() && self.link.is_none() && !self.sent,
            "Direct connection unavailable"
        );
        for file in ["ready.json", "confirm.json", "done.json"] {
            ensure!(
                matches!(self.directory.join(file).symlink_metadata(), Err(e) if e.kind()==std::io::ErrorKind::NotFound),
                "File-based request already in use"
            );
        }
        #[cfg(target_os = "macos")]
        {
            let plan = self.verified_plan(doc, audit, true)?;
            let installation = &self
                .profile
                .as_ref()
                .context("No browser profile")?
                .installation;
            self.link = Some(macos::start(plan, installation)?);
            Ok(())
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (doc, audit);
            anyhow::bail!("This build supports file exchange only")
        }
    }
}

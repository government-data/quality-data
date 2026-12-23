//! Who may ask quality's results' routes (`dataset-catalogs`): besides a
//! live machine token of the core's audience, the calling client must be
//! the machine client of a module that requires `quality-results` (as the
//! core keeps it with its client, the gate [`crate::orchestrator_callers`]
//! reads for orchestration). Until one is known, no caller passes.

use std::sync::{Arc, RwLock};

use crate::machine_tokens::{MachineCaller, MachineTokens};

/// The capability whose requirers' machine clients may call.
pub const QUALITY_RESULTS: &str = "quality-results";

/// Whether a module's registered client is the machine client of a module
/// that requires [`QUALITY_RESULTS`].
pub fn is_readers_client(client_credentials: bool, requires: &[String]) -> bool {
    client_credentials && requires.iter().any(|r| r == QUALITY_RESULTS)
}

/// The machine clients that may call now.
#[derive(Debug, Clone, Default)]
pub struct Readers(Arc<RwLock<Vec<String>>>);

impl Readers {
    /// Replaces the clients taken before.
    pub fn update(&self, clients: Vec<String>) {
        if let Ok(mut kept) = self.0.write() {
            *kept = clients;
        }
    }

    fn allows(&self, client: &str) -> bool {
        self.0
            .read()
            .is_ok_and(|kept| kept.iter().any(|c| c == client))
    }
}

/// Machine tokens that pass only for the clients of the modules that
/// require `quality-results`.
pub struct ReadersOnly {
    pub tokens: Arc<dyn MachineTokens>,
    pub readers: Readers,
}

impl std::fmt::Debug for ReadersOnly {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadersOnly")
            .field("readers", &self.readers)
            .finish_non_exhaustive()
    }
}

impl MachineTokens for ReadersOnly {
    fn client(&self, token: &str) -> Option<MachineCaller> {
        let caller = self.tokens.client(token)?;
        if self.readers.allows(&caller.client) {
            Some(caller)
        } else {
            tracing::warn!(
                client = caller.client,
                "a quality results route refused a client of no module that requires quality-results"
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Any;
    impl MachineTokens for Any {
        fn client(&self, token: &str) -> Option<MachineCaller> {
            Some(MachineCaller {
                client: token.to_owned(),
                machine: None,
            })
        }
    }

    #[test]
    fn only_a_requirers_machine_client_passes() {
        let readers = Readers::default();
        let only = ReadersOnly {
            tokens: Arc::new(Any),
            readers: readers.clone(),
        };
        assert!(only.client("bi-superset-machine").is_none(), "none known");
        readers.update(vec!["bi-superset-machine".into()]);
        assert!(only.client("bi-superset-machine").is_some());
        assert!(only.client("engine-trino-machine").is_none());
        readers.update(Vec::new());
        assert!(only.client("bi-superset-machine").is_none(), "removed");
    }

    #[test]
    fn a_readers_client_requires_quality_results_and_has_machine_tokens() {
        let requires = vec!["sql-query".to_owned(), QUALITY_RESULTS.to_owned()];
        assert!(is_readers_client(true, &requires));
        assert!(!is_readers_client(false, &requires));
        assert!(!is_readers_client(true, &["sql-query".to_owned()]));
    }
}

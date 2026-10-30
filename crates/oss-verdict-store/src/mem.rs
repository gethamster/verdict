//! In-memory store for tests. Can be switched "down" to simulate outages.

use crate::{ContractKey, IdemClaim, NewContract, Store, StoreError, StoredContract};
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// (scope, key) -> (request_hash, final status once completed)
type IdemMap = HashMap<(String, String), (String, Option<u16>)>;

#[derive(Default)]
pub struct MemStore {
    down: AtomicBool,
    contracts: Mutex<Vec<StoredContract>>,
    idem: Mutex<IdemMap>,
}

impl MemStore {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set_down(&self, down: bool) {
        self.down.store(down, Ordering::SeqCst);
    }
    fn up(&self) -> Result<(), StoreError> {
        if self.down.load(Ordering::SeqCst) {
            Err(StoreError::Unavailable("mem store is down".into()))
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl Store for MemStore {
    async fn ping(&self) -> Result<(), StoreError> {
        self.up()
    }
    async fn migration_version(&self) -> Result<Option<i64>, StoreError> {
        self.up()?;
        Ok(Some(4))
    }
    async fn insert_contract(&self, c: NewContract) -> Result<StoredContract, StoreError> {
        self.up()?;
        let mut all = self.contracts.lock().expect("lock");
        if all.iter().any(|s| s.contract.key == c.key) {
            return Err(StoreError::Conflict("contract version exists".into()));
        }
        let s = StoredContract {
            id: all.len() as i64 + 1,
            contract: c,
            frozen_at: chrono::Utc::now(),
        };
        all.push(s.clone());
        Ok(s)
    }
    async fn get_contract(&self, k: &ContractKey) -> Result<Option<StoredContract>, StoreError> {
        self.up()?;
        let all = self.contracts.lock().expect("lock");
        Ok(all.iter().find(|s| &s.contract.key == k).cloned())
    }
    async fn idem_claim(&self, s: &str, k: &str, h: &str) -> Result<IdemClaim, StoreError> {
        self.up()?;
        let mut m = self.idem.lock().expect("lock");
        Ok(match m.get(&(s.into(), k.into())) {
            None => {
                m.insert((s.into(), k.into()), (h.into(), None));
                IdemClaim::New
            }
            Some((hash, _)) if hash != h => IdemClaim::Mismatch,
            Some((_, None)) => IdemClaim::InProgress,
            Some((_, Some(st))) => IdemClaim::Replay { status: *st },
        })
    }
    async fn idem_complete(&self, s: &str, k: &str, st: u16) -> Result<(), StoreError> {
        self.up()?;
        if let Some(e) = self
            .idem
            .lock()
            .expect("lock")
            .get_mut(&(s.into(), k.into()))
        {
            e.1 = Some(st);
        }
        Ok(())
    }
    async fn idem_release(&self, s: &str, k: &str) -> Result<(), StoreError> {
        self.up()?;
        self.idem
            .lock()
            .expect("lock")
            .remove(&(s.into(), k.into()));
        Ok(())
    }
}

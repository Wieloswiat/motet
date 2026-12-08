use motet_rules::Did;
use motet_tenor::shard::{Op, Txn};
use motet_tenor::spaces::{self, SpaceError};
use motet_tenor::store::keys;

// Model a legacy tombstone so audit rollback does not require supported deletion.
pub(super) struct MarkAuditSpaceDeleted(pub(super) Did);

impl Op for MarkAuditSpaceDeleted {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let space = spaces::world_space(&self.0, spaces::GMS)?;
        let mut info = spaces::info_txn(txn, &space).await?;
        info.deleted = true;
        txn.put(keys::space_info(&space), serde_json::to_vec(&info)?.into());
        Ok(())
    }
}

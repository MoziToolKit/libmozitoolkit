//! # Delta Staging Buffer (RFC v3.1 Section 5.2)
//!
//! Stages in-flight DELTA_OP and PALETTE_UPDATE packets arriving during Baseline transmission
//! and aligns with Snapshot Sequence barrier S for ordered replay.

use std::collections::VecDeque;

use crate::protocol::*;

/// Staging queue for in-flight delta packets.
#[derive(Debug, Default)]
pub(crate) struct DeltaStagingBuffer {
    queue: VecDeque<(u64, Packet)>,
    total_bytes: usize,
}

impl DeltaStagingBuffer {
    pub(crate) fn new() -> Self {
        Self {
            queue: VecDeque::new(),
            total_bytes: 0,
        }
    }

    /// Clears the staging buffer completely.
    pub(crate) fn clear(&mut self) {
        self.queue.clear();
        self.total_bytes = 0;
    }

    /// Pushes an in-flight delta or palette update packet with its sequence ID.
    pub(crate) fn push(
        &mut self,
        seq_id: u64,
        packet: Packet,
        approximate_bytes: usize,
    ) -> Result<(), ResyncReason> {
        if self.queue.len() >= MAX_DELTA_STAGING_BATCHES || self.total_bytes >= 16 * 1024 * 1024 {
            return Err(ResyncReason::StateHashMismatch);
        }
        self.queue.push_back((seq_id, packet));
        self.total_bytes += approximate_bytes;
        Ok(())
    }

    /// Discards all packets with sequence <= snapshot_seq S, and verifies that
    /// the remaining packets start exactly at S + 1 and are strictly contiguous.
    pub(crate) fn drain_replaying_after_snapshot(
        &mut self,
        snapshot_seq: u64,
    ) -> Result<Vec<Packet>, ResyncReason> {
        // Discard any packet <= S
        while let Some((seq, _)) = self.queue.front() {
            if *seq <= snapshot_seq {
                self.queue.pop_front();
            } else {
                break;
            }
        }

        if self.queue.is_empty() {
            self.total_bytes = 0;
            return Ok(Vec::new());
        }

        // Verify gap between snapshot_seq and first staged packet
        let first_seq = self.queue.front().ok_or(ResyncReason::SequenceGap)?.0;
        let expected_first = snapshot_seq
            .checked_add(1)
            .ok_or(ResyncReason::SequenceGap)?;
        if first_seq != expected_first {
            self.queue.clear();
            self.total_bytes = 0;
            return Err(ResyncReason::SequenceGap);
        }

        let mut result = Vec::with_capacity(self.queue.len());
        let mut expected = first_seq;
        while let Some((seq, pkt)) = self.queue.pop_front() {
            if seq != expected {
                self.queue.clear();
                self.total_bytes = 0;
                return Err(ResyncReason::SequenceGap);
            }
            result.push(pkt);
            expected = match expected.checked_add(1) {
                Some(next) => next,
                None if self.queue.is_empty() => break,
                None => {
                    self.queue.clear();
                    self.total_bytes = 0;
                    return Err(ResyncReason::SequenceGap);
                }
            };
        }

        self.total_bytes = 0;
        Ok(result)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_staging_purge_and_gap_detection() {
        let mut staging = DeltaStagingBuffer::new();

        let dummy_pkt = |seq: u64| Packet::DeltaOp {
            epoch: 1,
            seq_id: seq,
            palette_revision: 1,
            count: 0,
            batch_xxhash64: 0,
            changes: Vec::new(),
        };

        staging.push(9, dummy_pkt(9), 10).unwrap();
        staging.push(10, dummy_pkt(10), 10).unwrap();
        staging.push(11, dummy_pkt(11), 10).unwrap();
        staging.push(12, dummy_pkt(12), 10).unwrap();

        // Baseline completed at snapshot sequence S = 10
        let replayed = staging.drain_replaying_after_snapshot(10).unwrap();
        assert_eq!(replayed.len(), 2);

        // Gap detection
        staging.push(15, dummy_pkt(15), 10).unwrap();
        let err = staging.drain_replaying_after_snapshot(10);
        assert_eq!(err, Err(ResyncReason::SequenceGap));
    }

    #[test]
    fn test_empty_staging_drain_does_not_panic() {
        let mut staging = DeltaStagingBuffer::new();
        let res = staging.drain_replaying_after_snapshot(100);
        assert!(res.is_ok());
        assert_eq!(res.unwrap(), Vec::<Packet>::new());
    }

    #[test]
    fn test_staging_drain_purged_all_does_not_panic() {
        let mut staging = DeltaStagingBuffer::new();
        let dummy_pkt = |seq: u64| Packet::DeltaOp {
            epoch: 1,
            seq_id: seq,
            palette_revision: 1,
            count: 0,
            batch_xxhash64: 0,
            changes: Vec::new(),
        };
        staging.push(5, dummy_pkt(5), 10).unwrap();
        staging.push(10, dummy_pkt(10), 10).unwrap();
        let res = staging.drain_replaying_after_snapshot(10);
        assert!(res.is_ok());
        assert_eq!(res.unwrap(), Vec::<Packet>::new());
        assert_eq!(staging.total_bytes, 0);
    }

    #[test]
    fn test_staging_resets_total_bytes_on_purge_and_gap() {
        let mut staging = DeltaStagingBuffer::new();
        let dummy_pkt = |seq: u64| Packet::DeltaOp {
            epoch: 1,
            seq_id: seq,
            palette_revision: 1,
            count: 0,
            batch_xxhash64: 0,
            changes: Vec::new(),
        };

        // Repeatedly stage packets <= snapshot_seq and drain; total_bytes must not leak.
        for round in 0..20u64 {
            staging
                .push(round + 1, dummy_pkt(round + 1), 2 * 1024 * 1024)
                .expect("push must succeed without leaked byte budget");
            let drained = staging
                .drain_replaying_after_snapshot(round + 1)
                .expect("drain");
            assert!(drained.is_empty());
            assert_eq!(staging.total_bytes, 0);
        }

        // Gap error must also clear queue and reset total_bytes.
        staging
            .push(10, dummy_pkt(10), 8 * 1024 * 1024)
            .expect("push 10");
        staging
            .push(12, dummy_pkt(12), 8 * 1024 * 1024)
            .expect("push 12");
        assert_eq!(
            staging.drain_replaying_after_snapshot(9),
            Err(ResyncReason::SequenceGap)
        );
        assert!(staging.is_empty());
        assert_eq!(staging.total_bytes, 0);
    }
}

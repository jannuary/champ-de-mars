use std::{collections::VecDeque, sync::Arc};

pub const VIDEO_STREAM: usize = 0;

#[derive(Clone)]
pub struct EncodedPacket {
    pub stream: usize,
    pub presented_at_microseconds: i64,
    pub duration_microseconds: i64,
    pub is_keyframe: bool,
    pub data: Arc<[u8]>,
}

impl EncodedPacket {
    fn starts_a_playable_video_section(&self) -> bool {
        self.stream == VIDEO_STREAM && self.is_keyframe
    }
}

// Packets of every stream in arrival order. A clip can only start on a video
// keyframe, so the ring always begins with the newest keyframe that is at
// least `kept_microseconds` old, and holds a little more than that length.
pub struct PacketRing {
    packets: VecDeque<EncodedPacket>,
    kept_microseconds: i64,
}

impl PacketRing {
    pub fn new(kept_microseconds: i64) -> Self {
        Self {
            packets: VecDeque::new(),
            kept_microseconds,
        }
    }

    pub fn push(&mut self, packet: EncodedPacket) {
        let begins_new_section = packet.starts_a_playable_video_section();
        let newest_video_time = packet.presented_at_microseconds;
        self.packets.push_back(packet);
        if begins_new_section {
            self.forget_sections_older_than(newest_video_time - self.kept_microseconds);
        }
    }

    fn index_of_last_keyframe_at_or_before(&self, time_microseconds: i64) -> Option<usize> {
        self.packets.iter().rposition(|packet| {
            packet.starts_a_playable_video_section()
                && packet.presented_at_microseconds <= time_microseconds
        })
    }

    fn forget_sections_older_than(&mut self, time_microseconds: i64) {
        let Some(first_kept) = self.index_of_last_keyframe_at_or_before(time_microseconds) else {
            return;
        };
        self.packets.drain(..first_kept);
    }

    fn newest_video_time(&self) -> Option<i64> {
        self.packets
            .iter()
            .rev()
            .find(|packet| packet.stream == VIDEO_STREAM)
            .map(|packet| packet.presented_at_microseconds)
    }

    // The last `length_microseconds` of every stream, starting on a video
    // keyframe, so slightly longer than asked. Sharing the packet data keeps
    // the lock short while the encoders carry on.
    pub fn latest(&self, length_microseconds: i64) -> Vec<EncodedPacket> {
        let Some(newest_video_time) = self.newest_video_time() else {
            return Vec::new();
        };
        let first_index = self
            .index_of_last_keyframe_at_or_before(newest_video_time - length_microseconds)
            .or_else(|| {
                self.packets
                    .iter()
                    .position(EncodedPacket::starts_a_playable_video_section)
            });
        let Some(first_index) = first_index else {
            return Vec::new();
        };
        let clip_start = self.packets[first_index].presented_at_microseconds;
        self.packets
            .iter()
            .skip(first_index)
            .filter(|packet| packet.presented_at_microseconds >= clip_start)
            .cloned()
            .collect()
    }
}

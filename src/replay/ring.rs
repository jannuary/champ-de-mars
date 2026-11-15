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
    byte_count: usize,
}

impl PacketRing {
    pub fn new(kept_microseconds: i64) -> Self {
        Self {
            packets: VecDeque::new(),
            kept_microseconds,
            byte_count: 0,
        }
    }

    #[cfg(test)]
    fn byte_count(&self) -> usize {
        self.byte_count
    }

    pub fn push(&mut self, packet: EncodedPacket) {
        let begins_new_section = packet.starts_a_playable_video_section();
        let newest_video_time = packet.presented_at_microseconds;
        self.byte_count += packet.data.len();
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
        for forgotten in self.packets.drain(..first_kept) {
            self.byte_count -= forgotten.data.len();
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    const AUDIO_STREAM: usize = 1;
    const SECOND: i64 = 1_000_000;
    const PACKET_BYTES: usize = 10;

    fn packet(stream: usize, time: i64, is_keyframe: bool) -> EncodedPacket {
        EncodedPacket {
            stream,
            presented_at_microseconds: time,
            duration_microseconds: 0,
            is_keyframe,
            data: Arc::from(vec![0u8; PACKET_BYTES]),
        }
    }

    // Video at 2 frames a second with a keyframe every 2 seconds, and one
    // audio packet alongside every video frame.
    fn ring_after(seconds: i64, kept_seconds: i64) -> PacketRing {
        let mut ring = PacketRing::new(kept_seconds * SECOND);
        for half_second in 0..seconds * 2 {
            let time = half_second * SECOND / 2;
            ring.push(packet(VIDEO_STREAM, time, half_second % 4 == 0));
            ring.push(packet(AUDIO_STREAM, time, true));
        }
        ring
    }

    fn times(packets: &[EncodedPacket], stream: usize) -> Vec<i64> {
        packets
            .iter()
            .filter(|packet| packet.stream == stream)
            .map(|packet| packet.presented_at_microseconds)
            .collect()
    }

    #[test]
    fn keeps_everything_until_a_keyframe_is_old_enough() {
        let ring = ring_after(5, 10);
        assert_eq!(ring.packets.len(), 20);
        assert_eq!(ring.byte_count(), 20 * PACKET_BYTES);
    }

    #[test]
    fn begins_on_the_newest_keyframe_that_covers_the_kept_length() {
        // The newest keyframe is at 28 s, so 10 s back is 18 s: the ring starts there.
        let ring = ring_after(30, 10);
        let first = ring.packets.front().unwrap();
        assert!(first.starts_a_playable_video_section());
        assert_eq!(first.presented_at_microseconds, 18 * SECOND);
        assert_eq!(ring.byte_count(), ring.packets.len() * PACKET_BYTES);
    }

    #[test]
    fn a_clip_starts_on_a_keyframe_and_covers_the_asked_length() {
        // The newest frame is at 29.5 s, so 5 s back is 24.5 s; the keyframe before it is at 24 s.
        let ring = ring_after(30, 10);
        let clip = ring.latest(5 * SECOND);
        assert!(clip[0].starts_a_playable_video_section());
        assert_eq!(times(&clip, VIDEO_STREAM)[0], 24 * SECOND);
        assert_eq!(*times(&clip, VIDEO_STREAM).last().unwrap(), 59 * SECOND / 2);
    }

    #[test]
    fn a_clip_has_no_audio_from_before_its_first_frame() {
        let mut ring = PacketRing::new(10 * SECOND);
        ring.push(packet(AUDIO_STREAM, 0, true));
        ring.push(packet(VIDEO_STREAM, SECOND, true));
        ring.push(packet(AUDIO_STREAM, SECOND / 2, true));
        ring.push(packet(AUDIO_STREAM, 2 * SECOND, true));
        let clip = ring.latest(10 * SECOND);
        assert_eq!(times(&clip, AUDIO_STREAM), vec![2 * SECOND]);
    }

    #[test]
    fn a_clip_longer_than_the_ring_is_the_whole_ring() {
        let ring = ring_after(4, 10);
        assert_eq!(ring.latest(60 * SECOND).len(), 16);
    }

    #[test]
    fn there_is_no_clip_before_the_first_keyframe() {
        let mut ring = PacketRing::new(10 * SECOND);
        assert!(ring.latest(SECOND).is_empty());
        ring.push(packet(AUDIO_STREAM, 0, true));
        ring.push(packet(VIDEO_STREAM, 0, false));
        assert!(ring.latest(SECOND).is_empty());
    }
}

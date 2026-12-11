// Length of an Ogg Vorbis song (Beat Saber: AudioClip.length, used for the song progress of the
// HUD and the end of the level). The sample rate is read from the Vorbis identification header,
// the number of samples is the granule position of the last Ogg page.

// Returns the length [s], or None if the data is not Ogg Vorbis.
pub fn ogg_vorbis_length(data: &[u8]) -> Option<f32> {
    let sample_rate = vorbis_sample_rate(data)?;
    let samples = last_granule_position(data)?;

    (sample_rate > 0).then(|| (samples as f64 / sample_rate as f64) as f32)
}

// Identification header of the first page: packet type 1, "vorbis", version (4 bytes), channels
// (1 byte), sample rate (4 bytes, little endian).
fn vorbis_sample_rate(data: &[u8]) -> Option<u32> {
    if !data.starts_with(b"OggS") {
        return None;
    }

    let segments = *data.get(26)? as usize;
    let packet = data.get(27 + segments..)?;

    if packet.len() < 16 || packet[0] != 1 || &packet[1..7] != b"vorbis" {
        return None;
    }

    Some(u32::from_le_bytes(packet[12..16].try_into().ok()?))
}

// Granule position of the last page (64 bit, little endian, at byte 6 of the page header).
fn last_granule_position(data: &[u8]) -> Option<u64> {
    let mut pos = data.len().checked_sub(27)?;

    loop {
        if &data[pos..pos + 4] == b"OggS" && data[pos + 4] == 0 {
            let granule = u64::from_le_bytes(data[pos + 6..pos + 14].try_into().ok()?);

            // -1: no packet ends on this page.
            if granule != u64::MAX {
                return Some(granule);
            }
        }

        if pos == 0 {
            return None;
        }

        pos -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(granule: u64, packet: &[u8]) -> Vec<u8> {
        let mut page = b"OggS".to_vec();
        page.push(0); // Version
        page.push(0); // Header type
        page.extend_from_slice(&granule.to_le_bytes());
        page.extend_from_slice(&[0; 12]); // Serial, sequence, checksum
        page.push(1); // Segments
        page.push(packet.len() as u8);
        page.extend_from_slice(packet);
        page
    }

    #[test]
    fn length_of_ogg_vorbis() {
        let mut id = vec![1];
        id.extend_from_slice(b"vorbis");
        id.extend_from_slice(&0u32.to_le_bytes());
        id.push(2);
        id.extend_from_slice(&44100u32.to_le_bytes());
        id.extend_from_slice(&[0; 14]);

        let mut data = page(0, &id);
        data.extend(page(44100, &[0; 30]));
        data.extend(page(44100 * 3 + 22050, &[0; 30]));
        data.extend(page(u64::MAX, &[0; 30]));

        assert_eq!(ogg_vorbis_length(&data), Some(3.5));
        assert_eq!(ogg_vorbis_length(b"ID3 not ogg data at all......."), None);
    }
}

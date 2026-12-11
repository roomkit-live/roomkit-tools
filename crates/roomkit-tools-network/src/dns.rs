//! The few DNS messages a multicast DNS sweep exchanges (RFC 1035, RFC 6762):
//! questions out, and the PTR, SRV, TXT, A and AAAA records of the answers in.
//!
//! Every packet comes from the network, so from anyone on it: the reader
//! bounds names, labels, compression jumps and records, and gives up on a
//! packet it cannot read rather than guessing.

use std::net::{Ipv4Addr, Ipv6Addr};

pub(crate) const A: u16 = 1;
pub(crate) const PTR: u16 = 12;
pub(crate) const TXT: u16 = 16;
pub(crate) const AAAA: u16 = 28;
pub(crate) const SRV: u16 = 33;
const CLASS_IN: u16 = 1;
/// RFC 1035 §2.3.4: a name is at most 255 bytes on the wire, a label 63.
const MAX_NAME_BYTES: usize = 255;
const MAX_LABEL_BYTES: usize = 63;
/// A pointer only points back, so a name cannot loop; this bounds the work of
/// a chain of pointers all the same.
const MAX_JUMPS: usize = 16;
/// The records read from one packet; a packet of 9,000 bytes holds fewer.
const MAX_RECORDS: usize = 256;
/// The `key=value` strings read from one TXT record.
const MAX_TXT_ENTRIES: usize = 64;

/// A domain name as its labels. A label may hold dots and any UTF-8, as a
/// DNS-SD instance name does ("Living Room TV").
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Name(Vec<String>);

impl Name {
    /// A name written with dots between its labels; for the crate's own
    /// constants, whose labels hold no dot.
    pub(crate) fn dotted(name: &str) -> Self {
        Self(
            name.split('.')
                .filter(|label| !label.is_empty())
                .map(str::to_owned)
                .collect(),
        )
    }

    pub(crate) fn labels(&self) -> &[String] {
        &self.0
    }

    /// The key two spellings of one name share: DNS compares names without
    /// regard to ASCII case. A dot inside a label is escaped.
    pub(crate) fn key(&self) -> String {
        self.0
            .iter()
            .map(|label| label.to_ascii_lowercase().replace('.', "\\."))
            .collect::<Vec<_>>()
            .join(".")
    }

    /// The name without its first label.
    pub(crate) fn parent(&self) -> Self {
        Self(self.0.iter().skip(1).cloned().collect())
    }

    pub(crate) fn first(&self) -> Option<&str> {
        self.0.first().map(String::as_str)
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

/// What a record says, for the types a sweep reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Data {
    Ptr(Name),
    Srv {
        port: u16,
        target: Name,
    },
    /// The record's `key=value` strings, keys in lower case; a key alone has
    /// an empty value.
    Txt(Vec<(String, String)>),
    A(Ipv4Addr),
    Aaaa(Ipv6Addr),
    Other,
}

/// A resource record of an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Record {
    pub(crate) name: Name,
    /// Zero says goodbye: the record no longer holds (RFC 6762 §10.1).
    pub(crate) ttl: u32,
    pub(crate) data: Data,
}

/// A query asking each of `questions`, a name and a record type, or None
/// when a name cannot be written (a label over 63 bytes) or there are too
/// many questions for the header.
pub(crate) fn query(id: u16, questions: &[(&Name, u16)]) -> Option<Vec<u8>> {
    let count = u16::try_from(questions.len()).ok()?;
    let mut packet = Vec::with_capacity(512);
    packet.extend_from_slice(&id.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes());
    packet.extend_from_slice(&count.to_be_bytes());
    packet.extend_from_slice(&[0; 6]);
    for (name, kind) in questions {
        let mut length = 1;
        for label in name.labels() {
            let bytes = label.as_bytes();
            if bytes.is_empty() || bytes.len() > MAX_LABEL_BYTES {
                return None;
            }
            length += bytes.len() + 1;
            packet.push(u8::try_from(bytes.len()).ok()?);
            packet.extend_from_slice(bytes);
        }
        if length > MAX_NAME_BYTES {
            return None;
        }
        packet.push(0);
        packet.extend_from_slice(&kind.to_be_bytes());
        packet.extend_from_slice(&CLASS_IN.to_be_bytes());
    }
    Some(packet)
}

/// The records of a response's answer, authority and additional sections,
/// or None for a packet that is no response or cannot be read whole.
pub(crate) fn records(packet: &[u8]) -> Option<Vec<Record>> {
    let mut reader = Reader { packet, at: 0 };
    let _id = reader.u16()?;
    let flags = reader.u16()?;
    if flags & 0x8000 == 0 {
        return None;
    }
    let questions = reader.u16()?;
    let total = [reader.u16()?, reader.u16()?, reader.u16()?]
        .into_iter()
        .map(usize::from)
        .sum::<usize>();
    for _ in 0..questions {
        reader.name()?;
        reader.u16()?;
        reader.u16()?;
    }
    let mut records = Vec::new();
    for _ in 0..total.min(MAX_RECORDS) {
        let name = reader.name()?;
        let kind = reader.u16()?;
        let _class = reader.u16()?;
        let ttl = reader.u32()?;
        let length = usize::from(reader.u16()?);
        let start = reader.at;
        let body = reader.bytes(length)?;
        let data = match kind {
            PTR => {
                let mut at = start;
                Data::Ptr(read_name(packet, &mut at)?)
            }
            SRV => {
                let port = u16::from_be_bytes(body.get(4..6)?.try_into().ok()?);
                let mut at = start + 6;
                Data::Srv {
                    port,
                    target: read_name(packet, &mut at)?,
                }
            }
            TXT => Data::Txt(txt(body)),
            A => Data::A(Ipv4Addr::from(<[u8; 4]>::try_from(body).ok()?)),
            AAAA => Data::Aaaa(Ipv6Addr::from(<[u8; 16]>::try_from(body).ok()?)),
            _ => Data::Other,
        };
        records.push(Record { name, ttl, data });
    }
    Some(records)
}

/// The strings of a TXT record (RFC 6763 §6), each `key=value` or a key
/// alone; a string without a key is skipped.
fn txt(body: &[u8]) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    let mut rest = body;
    while let Some((&length, tail)) = rest.split_first() {
        let Some(entry) = tail.get(..usize::from(length)) else {
            break;
        };
        rest = tail.get(usize::from(length)..).unwrap_or_default();
        let (key, value) = match entry.iter().position(|&byte| byte == b'=') {
            Some(equals) => (
                entry.get(..equals).unwrap_or_default(),
                entry.get(equals + 1..).unwrap_or_default(),
            ),
            None => (entry, &[][..]),
        };
        if key.is_empty() {
            continue;
        }
        entries.push((
            String::from_utf8_lossy(key).to_ascii_lowercase(),
            String::from_utf8_lossy(value).into_owned(),
        ));
        if entries.len() == MAX_TXT_ENTRIES {
            break;
        }
    }
    entries
}

struct Reader<'a> {
    packet: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn bytes(&mut self, length: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(length)?;
        let bytes = self.packet.get(self.at..end)?;
        self.at = end;
        Some(bytes)
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.bytes(2)?.try_into().ok()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.bytes(4)?.try_into().ok()?))
    }

    fn name(&mut self) -> Option<Name> {
        read_name(self.packet, &mut self.at)
    }
}

/// Read the name at `*at`, following compression pointers (RFC 1035 §4.1.4),
/// and move `*at` past the name as it is written there.
fn read_name(packet: &[u8], at: &mut usize) -> Option<Name> {
    let mut labels = Vec::new();
    let mut length = 1;
    let mut position = *at;
    let mut jumps = 0;
    loop {
        let byte = *packet.get(position)?;
        match byte & 0xC0 {
            0x00 if byte == 0 => {
                if jumps == 0 {
                    *at = position + 1;
                }
                return Some(Name(labels));
            }
            0x00 => {
                let start = position + 1;
                let end = start + usize::from(byte);
                let label = packet.get(start..end)?;
                length += label.len() + 1;
                if length > MAX_NAME_BYTES {
                    return None;
                }
                labels.push(String::from_utf8_lossy(label).into_owned());
                position = end;
            }
            0xC0 => {
                let low = *packet.get(position + 1)?;
                let target = usize::from(u16::from_be_bytes([byte & 0x3F, low]));
                if target >= position || jumps == MAX_JUMPS {
                    return None;
                }
                if jumps == 0 {
                    *at = position + 2;
                }
                jumps += 1;
                position = target;
            }
            // 0x40 and 0x80 are reserved label types.
            _ => return None,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A response holding `records`, each a name, a type and its data, with
    /// the names written whole (no compression).
    pub(crate) fn response(records: &[(&str, u16, Vec<u8>)]) -> Vec<u8> {
        let mut packet = vec![0, 0, 0x84, 0, 0, 0];
        packet.extend_from_slice(&u16::try_from(records.len()).unwrap().to_be_bytes());
        packet.extend_from_slice(&[0, 0, 0, 0]);
        for (name, kind, data) in records {
            packet.extend(encode(name));
            packet.extend_from_slice(&kind.to_be_bytes());
            packet.extend_from_slice(&[0, 1, 0, 0, 0, 120]);
            packet.extend_from_slice(&u16::try_from(data.len()).unwrap().to_be_bytes());
            packet.extend_from_slice(data);
        }
        packet
    }

    pub(crate) fn encode(name: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        for label in name.split('.').filter(|l| !l.is_empty()) {
            bytes.push(u8::try_from(label.len()).unwrap());
            bytes.extend_from_slice(label.as_bytes());
        }
        bytes.push(0);
        bytes
    }

    #[test]
    fn a_query_asks_each_question() {
        let name = Name::dotted("_googlecast._tcp.local");
        let packet = query(7, &[(&name, PTR)]).unwrap();
        assert_eq!(&packet[..6], &[0, 7, 0, 0, 0, 1]);
        assert!(packet.ends_with(&[0, 12, 0, 1]));
        let long = Name(vec!["x".repeat(64)]);
        assert!(query(1, &[(&long, PTR)]).is_none());
    }

    #[test]
    fn records_read_every_type_a_sweep_uses() {
        let mut srv = vec![0, 0, 0, 0, 0x1F, 0x49];
        srv.extend(encode("host-1.local"));
        let packet = response(&[
            (
                "_googlecast._tcp.local",
                PTR,
                encode("Kitchen._googlecast._tcp.local"),
            ),
            ("Kitchen._googlecast._tcp.local", SRV, srv),
            (
                "Kitchen._googlecast._tcp.local",
                TXT,
                b"\x05fn=Hi\x04flag\x02=x".to_vec(),
            ),
            ("host-1.local", A, vec![192, 0, 2, 7]),
            (
                "host-1.local",
                AAAA,
                vec![0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1],
            ),
        ]);
        let records = records(&packet).unwrap();
        assert_eq!(records.len(), 5);
        assert_eq!(
            records[0].data,
            Data::Ptr(Name::dotted("Kitchen._googlecast._tcp.local"))
        );
        assert_eq!(
            records[1].data,
            Data::Srv {
                port: 8009,
                target: Name::dotted("host-1.local")
            }
        );
        assert_eq!(
            records[2].data,
            Data::Txt(vec![
                ("fn".into(), "Hi".into()),
                ("flag".into(), String::new())
            ])
        );
        assert_eq!(records[3].data, Data::A(Ipv4Addr::new(192, 0, 2, 7)));
        assert!(matches!(records[4].data, Data::Aaaa(_)));
    }

    #[test]
    fn compression_pointers_are_followed_backwards_only() {
        // The answer's name points at the question's.
        let mut packet = vec![0, 0, 0x84, 0, 0, 1, 0, 1, 0, 0, 0, 0];
        packet.extend(encode("_hap._tcp.local"));
        packet.extend_from_slice(&[0, 12, 0, 1]);
        packet.extend_from_slice(&[0xC0, 12, 0, 12, 0, 1, 0, 0, 0, 10, 0, 2, 0xC0, 12]);
        let read = records(&packet).unwrap();
        assert_eq!(read[0].name, Name::dotted("_hap._tcp.local"));
        assert_eq!(read[0].data, Data::Ptr(Name::dotted("_hap._tcp.local")));

        // A pointer to itself, or forwards, ends the reading.
        let mut looping = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        looping.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 10, 0, 0]);
        assert!(records(&looping).is_none());
        let mut forwards = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        forwards.extend_from_slice(&[0xC0, 40, 0, 1, 0, 1, 0, 0, 0, 10, 0, 0]);
        assert!(records(&forwards).is_none());
    }

    #[test]
    fn unreadable_packets_are_refused() {
        // A question, a truncated header, a record past the end, a reserved
        // label type and an overlong name.
        assert!(records(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_none());
        assert!(records(&[0, 0, 0x84]).is_none());
        let mut truncated = response(&[("a.local", A, vec![192, 0, 2, 1])]);
        truncated.pop();
        assert!(records(&truncated).is_none());
        let mut reserved = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0x40];
        reserved.extend_from_slice(&[0; 10]);
        assert!(records(&reserved).is_none());
        let long = vec!["a".repeat(63); 5].join(".");
        assert!(records(&response(&[(&long, A, vec![192, 0, 2, 1])])).is_none());
        // An A record of the wrong size is no address.
        assert!(records(&response(&[("a.local", A, vec![1, 2, 3])])).is_none());
    }

    #[test]
    fn names_compare_without_case_and_keep_dots_inside_labels() {
        let name = Name(vec!["My.TV".into(), "_HTTP".into(), "_tcp".into()]);
        assert_eq!(name.key(), "my\\.tv._http._tcp");
        assert_eq!(name.parent().key(), "_http._tcp");
        assert_eq!(name.first(), Some("My.TV"));
    }

    #[test]
    fn txt_entries_are_bounded() {
        let mut body = Vec::new();
        for index in 0..100 {
            let entry = format!("k{index}=v");
            body.push(u8::try_from(entry.len()).unwrap());
            body.extend_from_slice(entry.as_bytes());
        }
        assert_eq!(txt(&body).len(), MAX_TXT_ENTRIES);
        // A length past the end stops the reading.
        assert_eq!(txt(&[9, b'a']), Vec::new());
    }
}

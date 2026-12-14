//! Zero-allocation RFC 6762 / DNS-SD mDNS query matcher and response builder (`no_std`).

pub const MDNS_PORT: u16 = 5353;
pub const MDNS_MULTICAST_V4: [u8; 4] = [224, 0, 0, 251];
pub const DEFAULT_MDNS_TTL: u32 = 120;

const QTYPE_A: u16 = 1;
const QTYPE_PTR: u16 = 12;
const QTYPE_TXT: u16 = 16;
const QTYPE_SRV: u16 = 33;
const QTYPE_ANY: u16 = 255;

const CLASS_IN: u16 = 1;
const CLASS_IN_FLUSH: u16 = 0x8001;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdnsMatch {
    HostA { unicast: bool },
    HttpService { unicast: bool },
}

/// Parse an incoming mDNS UDP packet and determine whether we should reply.
pub fn match_query(pkt: &[u8], host_label: &str) -> Option<MdnsMatch> {
    if pkt.len() < 12 {
        return None;
    }
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    // QR bit (0x8000) must be 0 (query, not response).
    if (flags & 0x8000) != 0 {
        return None;
    }
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]);
    if qdcount == 0 {
        return None;
    }

    let mut offset = 12usize;
    let mut name_buf = [0u8; 128];
    let mut found_host: Option<bool> = None;

    for _ in 0..qdcount {
        let (name_len, next_off) = decode_qname(pkt, offset, &mut name_buf)?;
        offset = next_off;
        if offset + 4 > pkt.len() {
            return None;
        }
        let qtype = u16::from_be_bytes([pkt[offset], pkt[offset + 1]]);
        let qclass_raw = u16::from_be_bytes([pkt[offset + 2], pkt[offset + 3]]);
        offset += 4;

        let unicast = (qclass_raw & 0x8000) != 0;
        let qclass = qclass_raw & 0x7FFF;
        if qclass != CLASS_IN && qclass != QTYPE_ANY {
            continue;
        }

        let name = core::str::from_utf8(&name_buf[..name_len]).ok()?;

        // Check `<host>.local`
        if eq_host_local(name, host_label) && (qtype == QTYPE_A || qtype == QTYPE_ANY) {
            found_host = Some(unicast);
        }

        // Check `_http._tcp.local`, `_services._dns-sd._udp.local`, or `<host>._http._tcp.local`
        if (name.eq_ignore_ascii_case("_http._tcp.local")
            || name.eq_ignore_ascii_case("_services._dns-sd._udp.local"))
            && (qtype == QTYPE_PTR || qtype == QTYPE_ANY)
        {
            return Some(MdnsMatch::HttpService { unicast });
        }
        if eq_service_instance(name, host_label)
            && (qtype == QTYPE_SRV || qtype == QTYPE_TXT || qtype == QTYPE_ANY)
        {
            return Some(MdnsMatch::HttpService { unicast });
        }
    }

    found_host.map(|unicast| MdnsMatch::HostA { unicast })
}

/// Build an unsolicited or solicited RFC 6762 `A` record response for `<host_label>.local`.
pub fn build_a_response(host_label: &str, ip: [u8; 4], ttl: u32, buf: &mut [u8; 512]) -> usize {
    let mut w = Writer::new(buf);
    w.write_header(1);
    w.write_labels(&[host_label, "local"]);
    w.write_u16(QTYPE_A);
    w.write_u16(CLASS_IN_FLUSH);
    w.write_u32(ttl);
    w.write_u16(4);
    w.write_bytes(&ip);
    w.pos
}

/// Build an RFC 6762 / DNS-SD response advertising `_http._tcp.local` + `<host_label>.local`.
pub fn build_service_response(
    host_label: &str,
    port: u16,
    ip: [u8; 4],
    ttl: u32,
    buf: &mut [u8; 512],
) -> usize {
    let mut w = Writer::new(buf);
    w.write_header(4);

    // 1. PTR: _http._tcp.local -> <host>._http._tcp.local
    w.write_labels(&["_http", "_tcp", "local"]);
    w.write_u16(QTYPE_PTR);
    w.write_u16(CLASS_IN);
    w.write_u32(ttl);
    let ptr_rdlen_pos = w.reserve_u16();
    w.write_labels(&[host_label, "_http", "_tcp", "local"]);
    w.patch_rdlen(ptr_rdlen_pos);

    // 2. SRV: <host>._http._tcp.local -> 0 0 <port> <host>.local
    w.write_labels(&[host_label, "_http", "_tcp", "local"]);
    w.write_u16(QTYPE_SRV);
    w.write_u16(CLASS_IN_FLUSH);
    w.write_u32(ttl);
    let srv_rdlen_pos = w.reserve_u16();
    w.write_u16(0); // priority
    w.write_u16(0); // weight
    w.write_u16(port);
    w.write_labels(&[host_label, "local"]);
    w.patch_rdlen(srv_rdlen_pos);

    // 3. TXT: <host>._http._tcp.local -> "path=/"
    w.write_labels(&[host_label, "_http", "_tcp", "local"]);
    w.write_u16(QTYPE_TXT);
    w.write_u16(CLASS_IN_FLUSH);
    w.write_u32(ttl);
    let txt = b"path=/";
    w.write_u16((txt.len() + 1) as u16);
    w.write_u8(txt.len() as u8);
    w.write_bytes(txt);

    // 4. A: <host>.local -> ip
    w.write_labels(&[host_label, "local"]);
    w.write_u16(QTYPE_A);
    w.write_u16(CLASS_IN_FLUSH);
    w.write_u32(ttl);
    w.write_u16(4);
    w.write_bytes(&ip);

    w.pos
}

fn eq_host_local(name: &str, host_label: &str) -> bool {
    let Some(prefix) = strip_suffix_ignore_ascii_case(name, ".local") else {
        return false;
    };
    prefix.eq_ignore_ascii_case(host_label)
}

fn eq_service_instance(name: &str, host_label: &str) -> bool {
    let Some(prefix) = strip_suffix_ignore_ascii_case(name, "._http._tcp.local") else {
        return false;
    };
    prefix.eq_ignore_ascii_case(host_label)
}

fn strip_suffix_ignore_ascii_case<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    if s.len() < suffix.len() {
        return None;
    }
    let split = s.len() - suffix.len();
    if s.is_char_boundary(split) && s[split..].eq_ignore_ascii_case(suffix) {
        Some(&s[..split])
    } else {
        None
    }
}

fn decode_qname(pkt: &[u8], start: usize, out: &mut [u8; 128]) -> Option<(usize, usize)> {
    let mut pos = start;
    let mut out_len = 0usize;
    let mut jumped = false;
    let mut next_after_name = start;
    let mut hops = 0u8;

    loop {
        if pos >= pkt.len() || hops > 8 {
            return None;
        }
        let len = pkt[pos];
        if len == 0 {
            if !jumped {
                next_after_name = pos + 1;
            }
            return Some((out_len, next_after_name));
        }
        if (len & 0xC0) == 0xC0 {
            if pos + 1 >= pkt.len() {
                return None;
            }
            if !jumped {
                next_after_name = pos + 2;
                jumped = true;
            }
            let ptr = (((len & 0x3F) as usize) << 8) | (pkt[pos + 1] as usize);
            if ptr >= pkt.len() {
                return None;
            }
            pos = ptr;
            hops += 1;
            continue;
        }
        let label_len = len as usize;
        pos += 1;
        if pos + label_len > pkt.len() {
            return None;
        }
        if out_len > 0 {
            if out_len >= out.len() {
                return None;
            }
            out[out_len] = b'.';
            out_len += 1;
        }
        if out_len + label_len > out.len() {
            return None;
        }
        out[out_len..out_len + label_len].copy_from_slice(&pkt[pos..pos + label_len]);
        out_len += label_len;
        pos += label_len;
    }
}

struct Writer<'a> {
    buf: &'a mut [u8; 512],
    pos: usize,
}

impl<'a> Writer<'a> {
    fn new(buf: &'a mut [u8; 512]) -> Self {
        Self { buf, pos: 0 }
    }

    fn write_u8(&mut self, v: u8) {
        if self.pos < self.buf.len() {
            self.buf[self.pos] = v;
            self.pos += 1;
        }
    }

    fn write_u16(&mut self, v: u16) {
        self.write_bytes(&v.to_be_bytes());
    }

    fn write_u32(&mut self, v: u32) {
        self.write_bytes(&v.to_be_bytes());
    }

    fn write_bytes(&mut self, data: &[u8]) {
        let avail = self.buf.len().saturating_sub(self.pos);
        let n = avail.min(data.len());
        self.buf[self.pos..self.pos + n].copy_from_slice(&data[..n]);
        self.pos += n;
    }

    fn write_header(&mut self, ancount: u16) {
        self.write_u16(0); // ID = 0 per RFC 6762
        self.write_u16(0x8400); // QR=1 (response), AA=1 (authoritative)
        self.write_u16(0); // QDCOUNT
        self.write_u16(ancount); // ANCOUNT
        self.write_u16(0); // NSCOUNT
        self.write_u16(0); // ARCOUNT
    }

    fn write_labels(&mut self, labels: &[&str]) {
        for label in labels {
            let b = label.as_bytes();
            let n = b.len().min(63);
            self.write_u8(n as u8);
            self.write_bytes(&b[..n]);
        }
        self.write_u8(0);
    }

    fn reserve_u16(&mut self) -> usize {
        let p = self.pos;
        self.write_u16(0);
        p
    }

    fn patch_rdlen(&mut self, pos: usize) {
        let rdlen = self.pos.saturating_sub(pos + 2) as u16;
        if pos + 2 <= self.buf.len() {
            let bytes = rdlen.to_be_bytes();
            self.buf[pos] = bytes[0];
            self.buf[pos + 1] = bytes[1];
        }
    }
}

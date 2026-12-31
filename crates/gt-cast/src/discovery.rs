use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use gt_core::{CastDevice, CastProtocol};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;
use tracing::debug;

const MDNS_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_PORT: u16 = 5353;
const SSDP_ADDR: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
const SSDP_PORT: u16 = 1900;

/// Discovers Chromecast, AirPlay, and DLNA/UPnP MediaRenderer devices concurrently on the local LAN.
pub async fn discover_all_devices(http: &reqwest::Client, timeout: Duration) -> Vec<CastDevice> {
    let (mdns_res, dlna_res) = tokio::join!(
        discover_mdns_devices(timeout),
        discover_dlna_devices(http, timeout),
    );

    let mut by_id: HashMap<String, CastDevice> = HashMap::new();
    for dev in mdns_res.into_iter().chain(dlna_res) {
        by_id.entry(dev.id.clone()).or_insert(dev);
    }
    let mut devices: Vec<CastDevice> = by_id.into_values().collect();
    devices.sort_by_key(|a| a.name.to_lowercase());
    devices
}

/// Builds a standard RFC 6762 mDNS PTR query packet for a service name (e.g. `_googlecast._tcp.local`).
pub fn build_mdns_ptr_query(service_name: &str) -> Vec<u8> {
    let mut pkt = vec![
        0x00, 0x00, // Transaction ID
        0x00, 0x00, // Standard query flags
        0x00, 0x01, // QDCOUNT = 1
        0x00, 0x00, // ANCOUNT = 0
        0x00, 0x00, // NSCOUNT = 0
        0x00, 0x00, // ARCOUNT = 0
    ];
    for label in service_name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            continue;
        }
        pkt.push(label.len() as u8);
        pkt.extend_from_slice(label.as_bytes());
    }
    pkt.push(0x00); // Root label
    pkt.extend_from_slice(&12u16.to_be_bytes()); // QTYPE = PTR (12)
    pkt.extend_from_slice(&0x8001u16.to_be_bytes()); // QCLASS = IN + unicast-response (QU)
    pkt
}

#[derive(Debug, Default)]
struct MdnsAccum {
    /// instance_name -> (service_type)
    ptrs: HashMap<String, String>,
    /// instance_name -> (port, target_host)
    srvs: HashMap<String, (u16, String)>,
    /// instance_name -> TXT key/value map
    txts: HashMap<String, HashMap<String, String>>,
    /// target_host (lowercase) -> IPv4 address
    addrs: HashMap<String, String>,
}

impl MdnsAccum {
    fn ingest_packet(&mut self, pkt: &[u8]) {
        if pkt.len() < 12 {
            return;
        }
        let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
        let ancount = u16::from_be_bytes([pkt[6], pkt[7]]) as usize;
        let nscount = u16::from_be_bytes([pkt[8], pkt[9]]) as usize;
        let arcount = u16::from_be_bytes([pkt[10], pkt[11]]) as usize;
        let mut pos = 12;

        for _ in 0..qdcount {
            let Some((_, next)) = read_dns_name(pkt, pos, 0) else {
                return;
            };
            if next + 4 > pkt.len() {
                return;
            }
            pos = next + 4;
        }

        let total_rr = ancount.saturating_add(nscount).saturating_add(arcount);
        for _ in 0..total_rr {
            let Some((name, next)) = read_dns_name(pkt, pos, 0) else {
                break;
            };
            if next + 10 > pkt.len() {
                break;
            }
            let rtype = u16::from_be_bytes([pkt[next], pkt[next + 1]]);
            let rdlen = u16::from_be_bytes([pkt[next + 8], pkt[next + 9]]) as usize;
            let rdata_start = next + 10;
            if rdata_start + rdlen > pkt.len() {
                break;
            }
            let rdata = &pkt[rdata_start..rdata_start + rdlen];

            match rtype {
                // PTR (12)
                12 => {
                    if let Some((instance, _)) = read_dns_name(pkt, rdata_start, 0) {
                        self.ptrs.insert(instance, name.to_ascii_lowercase());
                    }
                }
                // A (1)
                1 if rdlen == 4 => {
                    let ip = Ipv4Addr::new(rdata[0], rdata[1], rdata[2], rdata[3]).to_string();
                    self.addrs.insert(name.to_ascii_lowercase(), ip);
                }
                // SRV (33)
                33 if rdlen >= 6 => {
                    let port = u16::from_be_bytes([rdata[4], rdata[5]]);
                    if let Some((target, _)) = read_dns_name(pkt, rdata_start + 6, 0) {
                        self.srvs.insert(name, (port, target.to_ascii_lowercase()));
                    }
                }
                // TXT (16)
                16 => {
                    let entry = self.txts.entry(name).or_default();
                    let mut p = 0;
                    while p < rdata.len() {
                        let slen = rdata[p] as usize;
                        p += 1;
                        if p + slen > rdata.len() {
                            break;
                        }
                        let raw = String::from_utf8_lossy(&rdata[p..p + slen]);
                        if let Some((k, v)) = raw.split_once('=') {
                            entry.insert(k.to_ascii_lowercase(), v.to_string());
                        }
                        p += slen;
                    }
                }
                _ => {}
            }

            pos = rdata_start + rdlen;
        }
    }

    fn into_devices(self) -> Vec<CastDevice> {
        let mut out = Vec::new();
        for (instance, (port, target)) in &self.srvs {
            let lower_inst = instance.to_ascii_lowercase();
            let service = self
                .ptrs
                .get(instance)
                .map(|s| s.as_str())
                .unwrap_or(lower_inst.as_str());

            let protocol = if service.contains("_googlecast._tcp")
                || lower_inst.contains("_googlecast._tcp")
            {
                CastProtocol::Chromecast
            } else if service.contains("_raop._tcp")
                || lower_inst.contains("_raop._tcp")
                || service.contains("_airplay._tcp")
                || lower_inst.contains("_airplay._tcp")
            {
                CastProtocol::AirPlay
            } else {
                continue;
            };

            let Some(host) = self.addrs.get(target).cloned() else {
                continue;
            };
            let txt = self.txts.get(instance);

            let friendly_raw = instance.split('.').next().unwrap_or(instance).to_string();
            // RAOP instances are formatted as "<MAC>@<Friendly Name>"
            let raop_name = friendly_raw
                .split_once('@')
                .map(|(_, n)| n.to_string())
                .unwrap_or_else(|| friendly_raw.clone());

            let name = txt
                .and_then(|t| t.get("fn").cloned())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(raop_name);
            let model = txt
                .and_then(|t| t.get("md").or_else(|| t.get("am")).cloned())
                .filter(|s| !s.trim().is_empty());
            let unique = txt
                .and_then(|t| t.get("id").or_else(|| t.get("deviceid")).cloned())
                .unwrap_or_else(|| format!("{host}:{port}"));
            let id = format!("{:?}:{unique}", protocol).to_ascii_lowercase();

            out.push(CastDevice {
                id,
                name,
                model,
                protocol,
                host,
                port: *port,
                control_url: None,
                rendering_control_url: None,
            });
        }
        out
    }
}

fn read_dns_name(pkt: &[u8], mut offset: usize, depth: u8) -> Option<(String, usize)> {
    if depth > 12 || offset >= pkt.len() {
        return None;
    }
    let mut labels = Vec::new();
    let mut end_offset = offset;

    while offset < pkt.len() {
        let len = pkt[offset];
        if len == 0 {
            end_offset = offset + 1;
            break;
        }
        if (len & 0xC0) == 0xC0 {
            if offset + 1 >= pkt.len() {
                return None;
            }
            let ptr = (((len & 0x3F) as usize) << 8) | (pkt[offset + 1] as usize);
            end_offset = offset + 2;
            let (suffix, _) = read_dns_name(pkt, ptr, depth + 1)?;
            if !suffix.is_empty() {
                labels.push(suffix);
            }
            break;
        }
        let llen = len as usize;
        offset += 1;
        if offset + llen > pkt.len() {
            return None;
        }
        labels.push(String::from_utf8_lossy(&pkt[offset..offset + llen]).into_owned());
        offset += llen;
        end_offset = offset;
    }

    Some((labels.join("."), end_offset))
}

async fn discover_mdns_devices(timeout: Duration) -> Vec<CastDevice> {
    let sock = match bind_udp_multicast_capable() {
        Ok(s) => s,
        Err(err) => {
            debug!("mDNS socket bind failed: {err}");
            return Vec::new();
        }
    };

    let dest = SocketAddrV4::new(MDNS_ADDR, MDNS_PORT);
    for svc in [
        "_googlecast._tcp.local",
        "_raop._tcp.local",
        "_airplay._tcp.local",
    ] {
        let query = build_mdns_ptr_query(svc);
        let _ = sock.send_to(&query, dest).await;
    }

    let mut accum = MdnsAccum::default();
    let mut buf = vec![0u8; 4096];
    let deadline = tokio::time::Instant::now() + timeout;

    while let Ok(Ok((n, _peer))) = tokio::time::timeout_at(deadline, sock.recv_from(&mut buf)).await
    {
        accum.ingest_packet(&buf[..n]);
    }

    accum.into_devices()
}

fn bind_udp_multicast_capable() -> std::io::Result<UdpSocket> {
    let raw = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    raw.set_reuse_address(true)?;
    raw.set_nonblocking(true)?;
    raw.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0).into())?;
    let _ = raw.set_multicast_ttl_v4(2);
    let std_sock: std::net::UdpSocket = raw.into();
    UdpSocket::from_std(std_sock)
}

/// Parses `LOCATION:` URLs from an SSDP `M-SEARCH` HTTP/UDP response packet.
pub fn parse_ssdp_location(packet: &str) -> Option<String> {
    packet.lines().find_map(|line| {
        let lower = line.to_ascii_lowercase();
        lower
            .starts_with("location:")
            .then(|| line[9..].trim().to_string())
            .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
    })
}

/// Parses a UPnP MediaRenderer XML device descriptor into a `CastDevice` with resolved
/// `AVTransport` and `RenderingControl` SOAP URLs.
pub fn parse_upnp_renderer_xml(location_url: &str, xml: &str) -> Option<CastDevice> {
    let base = url::Url::parse(location_url).ok()?;
    let host = base.host_str()?.to_string();
    let port = base.port_or_known_default().unwrap_or(80);

    let name = extract_xml_tag(xml, "friendlyName")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("DLNA Speaker ({host})"));
    let model = extract_xml_tag(xml, "modelName").filter(|s| !s.trim().is_empty());
    let udn = extract_xml_tag(xml, "UDN").unwrap_or_else(|| location_url.to_string());

    let mut av_transport_url: Option<String> = None;
    let mut rendering_ctrl_url: Option<String> = None;

    for block in xml.split("<service>").skip(1) {
        let service_block = block.split("</service>").next().unwrap_or(block);
        let Some(stype) = extract_xml_tag(service_block, "serviceType") else {
            continue;
        };
        let Some(ctrl) = extract_xml_tag(service_block, "controlURL") else {
            continue;
        };
        let Ok(resolved) = base.join(ctrl.trim()) else {
            continue;
        };
        if stype.contains("AVTransport") {
            av_transport_url = Some(resolved.to_string());
        } else if stype.contains("RenderingControl") {
            rendering_ctrl_url = Some(resolved.to_string());
        }
    }

    let control_url = av_transport_url?;
    Some(CastDevice {
        id: format!("dlna:{}", udn.trim().to_ascii_lowercase()),
        name: decode_xml_entities(name.trim()),
        model: model.map(|m| decode_xml_entities(m.trim())),
        protocol: CastProtocol::Dlna,
        host,
        port,
        control_url: Some(control_url),
        rendering_control_url: rendering_ctrl_url,
    })
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].to_string())
}

fn decode_xml_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

async fn discover_dlna_devices(http: &reqwest::Client, timeout: Duration) -> Vec<CastDevice> {
    let sock = match bind_udp_multicast_capable() {
        Ok(s) => s,
        Err(err) => {
            debug!("SSDP socket bind failed: {err}");
            return Vec::new();
        }
    };

    let dest = SocketAddrV4::new(SSDP_ADDR, SSDP_PORT);
    for st in [
        "urn:schemas-upnp-org:device:MediaRenderer:1",
        "urn:schemas-upnp-org:service:AVTransport:1",
    ] {
        let msearch = format!(
            "M-SEARCH * HTTP/1.1\r\n\
             HOST: 239.255.255.250:1900\r\n\
             MAN: \"ssdp:discover\"\r\n\
             MX: 2\r\n\
             ST: {st}\r\n\r\n"
        );
        let _ = sock.send_to(msearch.as_bytes(), dest).await;
    }

    let mut locations: Vec<String> = Vec::new();
    let mut buf = vec![0u8; 4096];
    let deadline = tokio::time::Instant::now() + timeout;

    while let Ok(Ok((n, _peer))) = tokio::time::timeout_at(deadline, sock.recv_from(&mut buf)).await
    {
        let text = String::from_utf8_lossy(&buf[..n]);
        if let Some(loc) = parse_ssdp_location(&text)
            && !locations.contains(&loc)
        {
            locations.push(loc);
        }
    }

    let mut devices = Vec::new();
    for loc in locations {
        if let Ok(resp) = http.get(&loc).timeout(Duration::from_secs(3)).send().await
            && let Ok(xml) = resp.text().await
            && let Some(dev) = parse_upnp_renderer_xml(&loc, &xml)
        {
            devices.push(dev);
        }
    }
    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_dns_name(buf: &mut Vec<u8>, name: &str) {
        for label in name.trim_end_matches('.').split('.') {
            buf.push(label.len() as u8);
            buf.extend_from_slice(label.as_bytes());
        }
        buf.push(0);
    }

    #[test]
    fn parses_mdns_chromecast_and_airplay_records() {
        let q = build_mdns_ptr_query("_googlecast._tcp.local");
        assert!(q.len() > 20);

        // Build a synthetic mDNS response with SRV + TXT + A for a Chromecast speaker.
        let mut pkt = vec![
            0, 0, // id
            0x84, 0x00, // response flags
            0, 0, // qdcount
            0, 3, // ancount = 3 (SRV, TXT, A)
            0, 0, 0, 0,
        ];
        let inst = "LivingRoom._googlecast._tcp.local";
        let target = "livingroom.local";

        // 1. SRV record (port 8009)
        push_dns_name(&mut pkt, inst);
        pkt.extend_from_slice(&33u16.to_be_bytes());
        pkt.extend_from_slice(&1u16.to_be_bytes());
        pkt.extend_from_slice(&120u32.to_be_bytes());
        let mut srv_data = vec![0, 0, 0, 0];
        srv_data.extend_from_slice(&8009u16.to_be_bytes());
        push_dns_name(&mut srv_data, target);
        pkt.extend_from_slice(&(srv_data.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&srv_data);

        // 2. TXT record (fn=Living Room Nest, md=Nest Audio, id=abc123)
        push_dns_name(&mut pkt, inst);
        pkt.extend_from_slice(&16u16.to_be_bytes());
        pkt.extend_from_slice(&1u16.to_be_bytes());
        pkt.extend_from_slice(&120u32.to_be_bytes());
        let mut txt_data = Vec::new();
        for kv in ["fn=Living Room Nest", "md=Nest Audio", "id=abc123"] {
            txt_data.push(kv.len() as u8);
            txt_data.extend_from_slice(kv.as_bytes());
        }
        pkt.extend_from_slice(&(txt_data.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&txt_data);

        // 3. A record (192.168.1.55)
        push_dns_name(&mut pkt, target);
        pkt.extend_from_slice(&1u16.to_be_bytes());
        pkt.extend_from_slice(&1u16.to_be_bytes());
        pkt.extend_from_slice(&120u32.to_be_bytes());
        pkt.extend_from_slice(&4u16.to_be_bytes());
        pkt.extend_from_slice(&[192, 168, 1, 55]);

        let mut acc = MdnsAccum::default();
        acc.ingest_packet(&pkt);
        let devices = acc.into_devices();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].name, "Living Room Nest");
        assert_eq!(devices[0].model.as_deref(), Some("Nest Audio"));
        assert_eq!(devices[0].protocol, CastProtocol::Chromecast);
        assert_eq!(devices[0].host, "192.168.1.55");
        assert_eq!(devices[0].port, 8009);
    }

    #[test]
    fn parses_ssdp_location_and_upnp_renderer_xml() {
        let ssdp = "HTTP/1.1 200 OK\r\nLOCATION: http://192.168.1.88:1400/xml/device_description.xml\r\nST: urn:schemas-upnp-org:device:MediaRenderer:1\r\n\r\n";
        let loc = parse_ssdp_location(ssdp).expect("ssdp location");
        assert_eq!(loc, "http://192.168.1.88:1400/xml/device_description.xml");

        let xml = r#"<root><device>
            <friendlyName>Denon Living Room &amp; TV</friendlyName>
            <modelName>AVR-X3800H</modelName>
            <UDN>uuid:denon-1234</UDN>
            <serviceList>
                <service>
                    <serviceType>urn:schemas-upnp-org:service:AVTransport:1</serviceType>
                    <controlURL>/upnp/control/AVTransport1</controlURL>
                </service>
                <service>
                    <serviceType>urn:schemas-upnp-org:service:RenderingControl:1</serviceType>
                    <controlURL>/upnp/control/RenderingControl1</controlURL>
                </service>
            </serviceList>
        </device></root>"#;
        let dev = parse_upnp_renderer_xml(&loc, xml).expect("parsed UPnP device");
        assert_eq!(dev.name, "Denon Living Room & TV");
        assert_eq!(dev.model.as_deref(), Some("AVR-X3800H"));
        assert_eq!(dev.protocol, CastProtocol::Dlna);
        assert_eq!(
            dev.control_url.as_deref(),
            Some("http://192.168.1.88:1400/upnp/control/AVTransport1")
        );
        assert_eq!(
            dev.rendering_control_url.as_deref(),
            Some("http://192.168.1.88:1400/upnp/control/RenderingControl1")
        );
    }
}

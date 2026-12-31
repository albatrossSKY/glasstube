use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use gt_core::CastDevice;

use crate::chromecast::CastLoadRequest;

const AV_TRANSPORT_NS: &str = "urn:schemas-upnp-org:service:AVTransport:1";
const RENDERING_CONTROL_NS: &str = "urn:schemas-upnp-org:service:RenderingControl:1";

/// Pure-Rust UPnP / DLNA MediaRenderer controller using SOAP 1.1 over HTTP.
#[derive(Debug, Clone)]
pub struct DlnaSession {
    http: reqwest::Client,
    control_url: String,
    rendering_control_url: Option<String>,
}

impl DlnaSession {
    pub fn new(http: reqwest::Client, device: &CastDevice) -> Result<Self> {
        let control_url = device
            .control_url
            .clone()
            .ok_or_else(|| anyhow!("DLNA device missing AVTransport controlURL"))?;
        Ok(Self {
            http,
            control_url,
            rendering_control_url: device.rendering_control_url.clone(),
        })
    }

    /// Sends `SetAVTransportURI` with full DIDL-Lite metadata followed by `Play`.
    pub async fn load_and_play(&self, req: &CastLoadRequest) -> Result<()> {
        let didl = build_didl_lite(req);
        let body = format!(
            "<u:SetAVTransportURI xmlns:u=\"{AV_TRANSPORT_NS}\">\
               <InstanceID>0</InstanceID>\
               <CurrentURI>{}</CurrentURI>\
               <CurrentURIMetaData>{}</CurrentURIMetaData>\
             </u:SetAVTransportURI>",
            xml_escape(&req.stream_url),
            xml_escape(&didl),
        );
        self.soap_call(
            &self.control_url,
            AV_TRANSPORT_NS,
            "SetAVTransportURI",
            &body,
        )
        .await?;
        self.play().await
    }

    pub async fn play(&self) -> Result<()> {
        let body = format!(
            "<u:Play xmlns:u=\"{AV_TRANSPORT_NS}\">\
               <InstanceID>0</InstanceID><Speed>1</Speed>\
             </u:Play>"
        );
        self.soap_call(&self.control_url, AV_TRANSPORT_NS, "Play", &body)
            .await?;
        Ok(())
    }

    pub async fn pause(&self) -> Result<()> {
        let body =
            format!("<u:Pause xmlns:u=\"{AV_TRANSPORT_NS}\"><InstanceID>0</InstanceID></u:Pause>");
        self.soap_call(&self.control_url, AV_TRANSPORT_NS, "Pause", &body)
            .await?;
        Ok(())
    }

    pub async fn stop(&self) -> Result<()> {
        let body =
            format!("<u:Stop xmlns:u=\"{AV_TRANSPORT_NS}\"><InstanceID>0</InstanceID></u:Stop>");
        self.soap_call(&self.control_url, AV_TRANSPORT_NS, "Stop", &body)
            .await?;
        Ok(())
    }

    pub async fn seek(&self, position_ms: u64) -> Result<()> {
        let target = format_hms(position_ms);
        let body = format!(
            "<u:Seek xmlns:u=\"{AV_TRANSPORT_NS}\">\
               <InstanceID>0</InstanceID>\
               <Unit>REL_TIME</Unit>\
               <Target>{target}</Target>\
             </u:Seek>"
        );
        self.soap_call(&self.control_url, AV_TRANSPORT_NS, "Seek", &body)
            .await?;
        Ok(())
    }

    /// Queries `(position_ms, duration_ms)` via `GetPositionInfo`.
    pub async fn get_position_info(&self) -> Result<(u64, u64)> {
        let body = format!(
            "<u:GetPositionInfo xmlns:u=\"{AV_TRANSPORT_NS}\">\
               <InstanceID>0</InstanceID>\
             </u:GetPositionInfo>"
        );
        let xml = self
            .soap_call(&self.control_url, AV_TRANSPORT_NS, "GetPositionInfo", &body)
            .await?;
        Ok(parse_position_info_xml(&xml))
    }

    pub async fn set_volume(&self, level: f32) -> Result<()> {
        let Some(url) = &self.rendering_control_url else {
            return Ok(());
        };
        let vol = (level.clamp(0.0, 1.0) * 100.0).round() as u32;
        let body = format!(
            "<u:SetVolume xmlns:u=\"{RENDERING_CONTROL_NS}\">\
               <InstanceID>0</InstanceID>\
               <Channel>Master</Channel>\
               <DesiredVolume>{vol}</DesiredVolume>\
             </u:SetVolume>"
        );
        self.soap_call(url, RENDERING_CONTROL_NS, "SetVolume", &body)
            .await?;
        Ok(())
    }

    pub async fn set_mute(&self, muted: bool) -> Result<()> {
        let Some(url) = &self.rendering_control_url else {
            return Ok(());
        };
        let val = if muted { "1" } else { "0" };
        let body = format!(
            "<u:SetMute xmlns:u=\"{RENDERING_CONTROL_NS}\">\
               <InstanceID>0</InstanceID>\
               <Channel>Master</Channel>\
               <DesiredMute>{val}</DesiredMute>\
             </u:SetMute>"
        );
        self.soap_call(url, RENDERING_CONTROL_NS, "SetMute", &body)
            .await?;
        Ok(())
    }

    async fn soap_call(
        &self,
        url: &str,
        service_ns: &str,
        action: &str,
        body_inner: &str,
    ) -> Result<String> {
        let envelope = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
             <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
                         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
               <s:Body>{body_inner}</s:Body>\
             </s:Envelope>"
        );
        let resp = self
            .http
            .post(url)
            .timeout(Duration::from_secs(6))
            .header("Content-Type", "text/xml; charset=\"utf-8\"")
            .header("SOAPAction", format!("\"{service_ns}#{action}\""))
            .body(envelope)
            .send()
            .await
            .with_context(|| format!("DLNA SOAP {action} request failed"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(anyhow!("DLNA SOAP {action} returned HTTP {status}"));
        }
        Ok(text)
    }
}

pub fn build_didl_lite(req: &CastLoadRequest) -> String {
    let art_tag = req
        .artwork_url
        .as_deref()
        .map(|u| format!("<upnp:albumArtURI>{}</upnp:albumArtURI>", xml_escape(u)))
        .unwrap_or_default();
    let dur_attr = req
        .duration_secs
        .map(|s| format!(" duration=\"{}\"", format_hms((s * 1000.0) as u64)))
        .unwrap_or_default();
    format!(
        "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" \
                    xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
                    xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\">\
           <item id=\"0\" parentID=\"-1\" restricted=\"1\">\
             <dc:title>{}</dc:title>\
             <upnp:artist>{}</upnp:artist>\
             {art_tag}\
             <upnp:class>object.item.audioItem.musicTrack</upnp:class>\
             <res protocolInfo=\"http-get:*:{}:*\"{dur_attr}>{}</res>\
           </item>\
         </DIDL-Lite>",
        xml_escape(&req.title),
        xml_escape(&req.subtitle),
        xml_escape(&req.content_type),
        xml_escape(&req.stream_url),
    )
}

pub fn format_hms(ms: u64) -> String {
    let secs = ms / 1000;
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

pub fn parse_hms_ms(raw: &str) -> u64 {
    let parts: Vec<u64> = raw
        .trim()
        .split(':')
        .filter_map(|p| p.split('.').next()?.parse::<u64>().ok())
        .collect();
    match parts.as_slice() {
        [h, m, s] => (h * 3600 + m * 60 + s) * 1000,
        [m, s] => (m * 60 + s) * 1000,
        _ => 0,
    }
}

pub fn parse_position_info_xml(xml: &str) -> (u64, u64) {
    let extract = |tag: &str| -> u64 {
        let open = format!("<{tag}>");
        let close = format!("</{tag}>");
        xml.find(&open)
            .and_then(|s| {
                let start = s + open.len();
                let end = xml[start..].find(&close)? + start;
                Some(parse_hms_ms(&xml[start..end]))
            })
            .unwrap_or(0)
    };
    (extract("RelTime"), extract("TrackDuration"))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use gt_core::CastProtocol;

    #[test]
    fn builds_valid_didl_lite_and_parses_hms() {
        let didl = build_didl_lite(&CastLoadRequest {
            stream_url: "http://192.168.1.5:9000/stream/abc/track.flac".into(),
            content_type: "audio/flac".into(),
            title: "Tom & Jerry".into(),
            subtitle: "Studio Band".into(),
            artwork_url: Some("https://img.example/cover.jpg".into()),
            duration_secs: Some(215.0),
        });
        assert!(didl.contains("Tom &amp; Jerry"));
        assert!(didl.contains("duration=\"00:03:35\""));
        assert!(didl.contains("http-get:*:audio/flac:*"));
        assert_eq!(parse_hms_ms("00:03:35"), 215_000);
        assert_eq!(
            parse_position_info_xml(
                "<RelTime>00:01:05</RelTime><TrackDuration>00:04:00</TrackDuration>"
            ),
            (65_000, 240_000)
        );
    }

    #[tokio::test]
    async fn dlna_session_sends_soap_actions_and_parses_position() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            for _ in 0..3 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                let body = if req.contains("GetPositionInfo") {
                    "<s:Envelope><s:Body><u:GetPositionInfoResponse><RelTime>00:00:42</RelTime><TrackDuration>00:03:10</TrackDuration></u:GetPositionInfoResponse></s:Body></s:Envelope>"
                } else {
                    "<s:Envelope><s:Body><ok/></s:Body></s:Envelope>"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        });

        let dev = CastDevice {
            id: "dlna:test".into(),
            name: "Test AVR".into(),
            model: None,
            protocol: CastProtocol::Dlna,
            host: "127.0.0.1".into(),
            port,
            control_url: Some(format!("http://127.0.0.1:{port}/avt")),
            rendering_control_url: None,
        };
        let sess = DlnaSession::new(reqwest::Client::new(), &dev).unwrap();
        sess.load_and_play(&CastLoadRequest {
            stream_url: "http://127.0.0.1:9999/a.m4a".into(),
            content_type: "audio/mp4".into(),
            title: "Track".into(),
            subtitle: "Artist".into(),
            artwork_url: None,
            duration_secs: Some(190.0),
        })
        .await
        .unwrap();
        let (pos, dur) = sess.get_position_info().await.unwrap();
        assert_eq!((pos, dur), (42_000, 190_000));
        server.await.unwrap();
    }
}

//! eWeLink cloud API for controlling devices paired to the
//! ZB Bridge-U. This way Alexa, the eWeLink app, and bmo can all
//! coexist without touching the existing Zigbee pairing.

use serde::{Deserialize, Serialize};

/// A single eWeLink device returned by `getDevices`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    #[serde(rename = "deviceid")]
    pub id: String,
    pub name: String,
    #[serde(rename = "productModel")]
    pub product_model: Option<String>,
    #[serde(rename = "extra")]
    pub extra: Option<DeviceExtra>,
    pub online: Option<bool>,
    pub params: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceExtra {
    pub model: Option<String>,
    pub uiid: Option<u32>,
}

/// Client for the eWeLink cloud API.
#[derive(Clone)]
pub struct EwelinkClient {
    email: String,
    password: String,
    region: String,
    http: reqwest::Client,
    at: Option<String>,
    api_key: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LoginResp {
    at: String,
    user: Option<LoginUser>,
    region: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LoginUser {
    apikey: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ApiResp<T> {
    error: i32,
    msg: Option<String>,
    data: Option<T>,
}

impl EwelinkClient {
    pub fn new(
        email: impl Into<String>,
        password: impl Into<String>,
        region: impl Into<String>,
    ) -> Self {
        Self {
            email: email.into(),
            password: password.into(),
            region: region.into(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .expect("reqwest client"),
            at: None,
            api_key: None,
        }
    }

    fn base_url(&self) -> String {
        match self.region.as_str() {
            "us" => "https://us-apia.coolkit.itead.cc".into(),
            "cn" => "https://cn-apia.coolkit.itead.cc".into(),
            "asia" => "https://asia-apia.coolkit.itead.cc".into(),
            "eu" | _ => "https://eu-apia.coolkit.itead.cc".into(),
        }
    }

    pub async fn login(&mut self) -> anyhow::Result<()> {
        let body = serde_json::json!({
            "appid": "YzneFH7RPc5MVcK0",
            "nonce": chrono_nonce(),
            "ts": chrono_ts(),
            "version": 8,
            "email": self.email,
            "password": sha1_hex(&self.password),
            "countryCode": "+34",
        });

        let resp = self
            .http
            .post(format!("{}/v2/user/login", self.base_url()))
            .json(&body)
            .send()
            .await?
            .error_for_status()?
            .json::<ApiResp<LoginResp>>()
            .await?;

        if resp.error != 0 {
            anyhow::bail!("eWeLink login error: {} ({:?})", resp.error, resp.msg);
        }
        let data = resp
            .data
            .ok_or_else(|| anyhow::anyhow!("eWeLink login: no data in response"))?;
        self.at = Some(data.at);
        self.api_key = data.user.and_then(|u| u.apikey);
        Ok(())
    }

    pub async fn list_devices(&self) -> anyhow::Result<Vec<Device>> {
        let at = self
            .at
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("not logged in"))?;
        let url = format!("{}/v2/device/thing", self.base_url());
        let resp = self
            .http
            .get(&url)
            .header("Authorization", format!("Bearer {at}"))
            .header("X-CK-Appid", "YzneFH7RPc5MVcK0")
            .send()
            .await?
            .error_for_status()?
            .json::<ApiResp<Vec<Device>>>()
            .await?;

        if resp.error != 0 {
            anyhow::bail!(
                "eWeLink list devices error: {} ({:?})",
                resp.error,
                resp.msg
            );
        }
        Ok(resp.data.unwrap_or_default())
    }

    pub async fn toggle(&self, device_id: &str) -> anyhow::Result<()> {
        self.set_switch(device_id, "toggle").await
    }

    pub async fn set_switch(&self, device_id: &str, state: &str) -> anyhow::Result<()> {
        let at = self
            .at
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("not logged in"))?;
        let url = format!("{}/v2/device/thing/status", self.base_url());
        let body = serde_json::json!({
            "type": 1,
            "id": device_id,
            "params": { "switch": state },
        });
        let resp = self
            .http
            .post(&url)
            .header("Authorization", format!("Bearer {at}"))
            .header("X-CK-Appid", "YzneFH7RPc5MVcK0")
            .header("X-CK-Nonce", chrono_nonce())
            .json(&body)
            .send()
            .await?
            .error_for_status()?
            .json::<ApiResp<serde_json::Value>>()
            .await?;

        if resp.error != 0 {
            anyhow::bail!("eWeLink set switch error: {} ({:?})", resp.error, resp.msg);
        }
        Ok(())
    }
}

// --- helpers ---

fn chrono_nonce() -> String {
    let mut buf = [0u8; 4];
    if let Err(_) = getrandom(&mut buf) {
        buf = [0x12, 0x34, 0x56, 0x78];
    }
    buf.iter().map(|b| format!("{:02x}", b)).collect()
}

fn chrono_ts() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().to_string())
        .unwrap_or_else(|_| "0".into())
}

fn sha1_hex(input: &str) -> String {
    fn sha1(msg: &[u8]) -> [u8; 20] {
        let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
        let ml = msg.len() * 8;
        let mut buf = msg.to_vec();
        buf.push(0x80);
        while buf.len() % 64 != 56 {
            buf.push(0);
        }
        buf.extend_from_slice(&(ml as u64).to_be_bytes());
        for chunk in buf.chunks(64) {
            let mut w = [0u32; 80];
            for i in 0..16 {
                w[i] = u32::from_be_bytes([
                    chunk[i * 4],
                    chunk[i * 4 + 1],
                    chunk[i * 4 + 2],
                    chunk[i * 4 + 3],
                ]);
            }
            for i in 16..80 {
                w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
            }
            let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
            for i in 0..80 {
                let (f, k) = match i {
                    0..=19 => ((b & c) | (!b & d), 0x5A827999),
                    20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                    40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                    _ => (b ^ c ^ d, 0xCA62C1D6),
                };
                let t = a
                    .rotate_left(5)
                    .wrapping_add(f)
                    .wrapping_add(e)
                    .wrapping_add(k)
                    .wrapping_add(w[i]);
                e = d;
                d = c;
                c = b.rotate_left(30);
                b = a;
                a = t;
            }
            h[0] = h[0].wrapping_add(a);
            h[1] = h[1].wrapping_add(b);
            h[2] = h[2].wrapping_add(c);
            h[3] = h[3].wrapping_add(d);
            h[4] = h[4].wrapping_add(e);
        }
        let mut out = [0u8; 20];
        for (i, &v) in h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
        }
        out
    }
    sha1(input.as_bytes())
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect()
}

#[cfg(unix)]
fn getrandom(buf: &mut [u8]) -> std::io::Result<()> {
    use std::fs::File;
    use std::io::Read;
    let mut f = File::open("/dev/urandom")?;
    f.read_exact(buf)?;
    Ok(())
}

#[cfg(not(unix))]
fn getrandom(buf: &mut [u8]) -> std::io::Result<()> {
    use std::time::SystemTime;
    let t = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    for (i, chunk) in buf.chunks_mut(8).enumerate() {
        let v = t.wrapping_add_add(i as u64);
        let bytes = v.to_le_bytes();
        for (j, b) in chunk.iter_mut().enumerate() {
            *b = bytes[j % 8];
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_of_abc() {
        assert_eq!(sha1_hex("abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }
}

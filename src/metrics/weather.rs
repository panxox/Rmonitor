use std::ptr;
use serde::Deserialize;
use windows_sys::Win32::Globalization::MultiByteToWideChar;
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
    INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
};

const CODEPAGE_GBK: u32 = 936;
const MAX_RESPONSE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WeatherInfo {
    pub city: String,
    pub temp_c: Option<i32>,
}

#[derive(Deserialize)]
struct PconlineGeo {
    pro: Option<String>,
    city: Option<String>,
}

#[derive(Deserialize)]
struct TencentWeatherResp {
    status: Option<i32>,
    data: Option<TencentWeatherData>,
}

#[derive(Deserialize)]
struct TencentWeatherData {
    observe: Option<TencentObserve>,
}

#[derive(Deserialize)]
struct TencentObserve {
    degree: Option<String>,
}

/// Fetches current city & temperature using WinHTTP (zero external HTTP/TLS crates).
/// If `custom_province` and `custom_city` are both non-empty, skips IP geolocation.
pub fn fetch_weather(custom_province: &str, custom_city: &str) -> Option<WeatherInfo> {
    let (province, city_full) = if !custom_province.trim().is_empty() && !custom_city.trim().is_empty() {
        (custom_province.trim().to_string(), custom_city.trim().to_string())
    } else {
        fetch_ip_location()?
    };

    let display_city = simplify_city_name(&city_full);
    let temp_c = fetch_tencent_temp(&province, &city_full);

    Some(WeatherInfo {
        city: display_city,
        temp_c,
    })
}

fn fetch_ip_location() -> Option<(String, String)> {
    let raw = https_get("whois.pconline.com.cn", "/ipJson.jsp?json=true")?;
    let text = decode_gbk_or_utf8(&raw)?;
    let geo: PconlineGeo = serde_json::from_str(text.trim()).ok()?;
    let pro = geo.pro.unwrap_or_default().trim().to_string();
    let city = geo.city.unwrap_or_default().trim().to_string();
    if pro.is_empty() && city.is_empty() {
        return None;
    }
    let effective_city = if city.is_empty() { pro.clone() } else { city };
    let effective_pro = if pro.is_empty() { effective_city.clone() } else { pro };
    Some((effective_pro, effective_city))
}

fn fetch_tencent_temp(province: &str, city: &str) -> Option<i32> {
    let path = format!(
        "/weather/common?source=pc&weather_type=observe&province={}&city={}",
        percent_encode_utf8(province),
        percent_encode_utf8(city)
    );
    let raw = https_get("wis.qq.com", &path)?;
    let text = std::str::from_utf8(&raw).ok()?;
    parse_tencent_temp_json(text)
}

pub(crate) fn parse_tencent_temp_json(json: &str) -> Option<i32> {
    let resp: TencentWeatherResp = serde_json::from_str(json).ok()?;
    if resp.status.unwrap_or(0) != 200 {
        return None;
    }
    let deg_str = resp.data?.observe?.degree?;
    let val = deg_str.trim().parse::<f32>().ok()?;
    if val.is_finite() && (-60.0..=65.0).contains(&val) {
        Some(val.round() as i32)
    } else {
        None
    }
}

pub(crate) fn simplify_city_name(city: &str) -> String {
    let trimmed = city.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() > 2 {
        if let Some(&last) = chars.last() {
            if matches!(last, '市' | '区' | '县' | '盟') {
                return chars[..chars.len() - 1].iter().collect();
            }
        }
    }
    trimmed.to_string()
}

pub(crate) fn percent_encode_utf8(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn decode_gbk_or_utf8(bytes: &[u8]) -> Option<String> {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Some(s.to_string());
    }
    if bytes.is_empty() {
        return None;
    }
    unsafe {
        let len = MultiByteToWideChar(
            CODEPAGE_GBK,
            0,
            bytes.as_ptr(),
            bytes.len() as i32,
            ptr::null_mut(),
            0,
        );
        if len <= 0 {
            return None;
        }
        let mut wide = vec![0u16; len as usize];
        let written = MultiByteToWideChar(
            CODEPAGE_GBK,
            0,
            bytes.as_ptr(),
            bytes.len() as i32,
            wide.as_mut_ptr(),
            len,
        );
        if written <= 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&wide[..written as usize]))
    }
}

struct WinHttpHandle(*mut std::ffi::c_void);

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

fn https_get(host: &str, path: &str) -> Option<Vec<u8>> {
    let agent: Vec<u16> = "Rmonitor/1.0\0".encode_utf16().collect();
    let host_w: Vec<u16> = host.encode_utf16().chain(std::iter::once(0)).collect();
    let verb_w: Vec<u16> = "GET\0".encode_utf16().collect();
    let path_w: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();

    let session = WinHttpHandle(unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            ptr::null(),
            ptr::null(),
            0,
        )
    });
    if session.0.is_null() {
        return None;
    }

    unsafe {
        WinHttpSetTimeouts(session.0, 4000, 4000, 4000, 5000);
    }

    let connect = WinHttpHandle(unsafe {
        WinHttpConnect(session.0, host_w.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0)
    });
    if connect.0.is_null() {
        return None;
    }

    let request = WinHttpHandle(unsafe {
        WinHttpOpenRequest(
            connect.0,
            verb_w.as_ptr(),
            path_w.as_ptr(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    });
    if request.0.is_null() {
        return None;
    }

    let sent = unsafe { WinHttpSendRequest(request.0, ptr::null(), 0, ptr::null(), 0, 0, 0) };
    if sent == 0 {
        return None;
    }

    if unsafe { WinHttpReceiveResponse(request.0, ptr::null_mut()) } == 0 {
        return None;
    }

    let mut body = Vec::new();
    loop {
        let mut avail: u32 = 0;
        if unsafe { WinHttpQueryDataAvailable(request.0, &mut avail) } == 0 || avail == 0 {
            break;
        }
        let to_read = (avail as usize).min(MAX_RESPONSE_BYTES.saturating_sub(body.len()));
        if to_read == 0 {
            break;
        }
        let start = body.len();
        body.resize(start + to_read, 0);
        let mut read: u32 = 0;
        if unsafe {
            WinHttpReadData(
                request.0,
                body[start..].as_mut_ptr() as *mut _,
                to_read as u32,
                &mut read,
            )
        } == 0
        {
            body.truncate(start);
            break;
        }
        body.truncate(start + read as usize);
        if read == 0 {
            break;
        }
    }

    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simplify_city_name() {
        assert_eq!(simplify_city_name("成都市"), "成都");
        assert_eq!(simplify_city_name("北京市"), "北京");
        assert_eq!(simplify_city_name("成都"), "成都");
        assert_eq!(simplify_city_name("哈尔滨市"), "哈尔滨");
    }

    #[test]
    fn test_percent_encode_utf8() {
        assert_eq!(percent_encode_utf8("成都"), "%E6%88%90%E9%83%BD");
        assert_eq!(percent_encode_utf8("abc-1"), "abc-1");
    }

    #[test]
    fn test_parse_tencent_temp_json() {
        let sample = r#"{"status":200,"message":"OK","data":{"observe":{"degree":"7"}}}"#;
        assert_eq!(parse_tencent_temp_json(sample), Some(7));
        let neg = r#"{"status":200,"data":{"observe":{"degree":"-5"}}}"#;
        assert_eq!(parse_tencent_temp_json(neg), Some(-5));
    }

    #[test]
    fn test_weather_live_fetch() {
        let info = fetch_weather("", "");
        println!("Live weather: {:?}", info);
        if let Some(w) = info {
            assert!(!w.city.is_empty());
        }
    }
}

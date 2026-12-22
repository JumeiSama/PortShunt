//! WinINet 的当前用户 LAN 配置。用同一次调用提交服务器、绕过列表和标志位，
//! PAC 模式连同原始 URL 备份和恢复；只处理当前用户的 LAN 设置，不更改 VPN 和机器策略。
use super::{Backend, Dictionary, Network};
use std::{ffi::c_void, mem::size_of, ptr::null_mut};

pub struct Windows;
const OPTIONS: u32 = 75;
const CHANGED: u32 = 39;
const REFRESH: u32 = 37;
#[repr(C)]
#[derive(Clone, Copy)]
union Data {
    number: u32,
    text: *mut u16,
    filetime: [u32; 2],
}
#[repr(C)]
struct OptionEntry {
    key: u32,
    value: Data,
}
#[repr(C)]
struct List {
    size: u32,
    connection: *mut u16,
    count: u32,
    error: u32,
    entries: *mut OptionEntry,
}
#[link(name = "wininet")]
unsafe extern "system" {
    fn InternetQueryOptionW(
        handle: *mut c_void,
        key: u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> i32;
    fn InternetSetOptionW(handle: *mut c_void, key: u32, data: *mut c_void, size: u32) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalFree(handle: *mut c_void) -> *mut c_void;
}
fn list(entries: &mut [OptionEntry]) -> List {
    List {
        size: size_of::<List>() as u32,
        connection: null_mut(),
        count: entries.len() as u32,
        error: 0,
        entries: entries.as_mut_ptr(),
    }
}
fn checked(success: i32) -> Result<(), String> {
    if success == 0 {
        Err(format!(
            "Windows 系统代理操作失败：{}",
            std::io::Error::last_os_error()
        ))
    } else {
        Ok(())
    }
}
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
const NAME: &str = "Windows · 当前用户";
impl Backend for Windows {
    fn primary(&self) -> Result<Network, String> {
        Ok(Network {
            id: "lan".into(),
            name: NAME.into(),
        })
    }
    fn read(&self, _: &str) -> Result<(String, Dictionary), String> {
        let mut entries = [1, 2, 3, 4].map(|key| OptionEntry {
            key,
            value: Data { text: null_mut() },
        });
        let mut query = list(&mut entries);
        let mut size = query.size;
        let mut data = Dictionary::new();
        // SAFETY: WinINet 同步填充四项，第一项为 DWORD，后三项是由系统分配的宽字符串，
        // 必须在转为自有数据后分别释放，不能将这些指针写入恢复记录。
        unsafe {
            checked(InternetQueryOptionW(
                null_mut(),
                OPTIONS,
                (&mut query as *mut List).cast(),
                &mut size,
            ))?;
            data.insert("WinFlags".into(), i64::from(entries[0].value.number).into());
            for (key, entry) in ["WinServer", "WinBypass", "WinPac"]
                .iter()
                .zip(&entries[1..])
            {
                let ptr = entry.value.text;
                let mut len = 0;
                if !ptr.is_null() {
                    while *ptr.add(len) != 0 {
                        len += 1;
                    }
                }
                let text = if len == 0 {
                    String::new()
                } else {
                    String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
                };
                if !ptr.is_null() {
                    GlobalFree(ptr.cast());
                }
                data.insert((*key).into(), text.into());
            }
        }
        Ok((NAME.into(), data))
    }
    fn replace(&self, id: &str, expected: &Dictionary, next: &Dictionary) -> Result<(), String> {
        if &self.read(id)?.1 != expected {
            return Err("系统代理已被其他应用修改，请重试".into());
        }
        let mut server = wide(next["WinServer"].as_string().ok_or("代理地址无效")?);
        let mut bypass = wide(next["WinBypass"].as_string().ok_or("代理例外列表无效")?);
        // 兼容升级前不含 WinPac 的恢复记录。旧版未写 PAC，使用当前系统值。
        let mut pac = wide(
            next.get("WinPac")
                .and_then(|v| v.as_string())
                .unwrap_or_default(),
        );
        let mut entries = [
            OptionEntry {
                key: 1,
                value: Data {
                    number: next["WinFlags"]
                        .as_unsigned_integer()
                        .ok_or("代理标志无效")? as u32,
                },
            },
            OptionEntry {
                key: 2,
                value: Data {
                    text: server.as_mut_ptr(),
                },
            },
            OptionEntry {
                key: 3,
                value: Data {
                    text: bypass.as_mut_ptr(),
                },
            },
            OptionEntry {
                key: 4,
                value: Data {
                    text: pac.as_mut_ptr(),
                },
            },
        ];
        let mut request = list(&mut entries);
        // SAFETY: 所有指针指向调用期间存活的栈变量或以 NUL 结尾的缓冲区。
        unsafe {
            checked(InternetSetOptionW(
                null_mut(),
                OPTIONS,
                (&mut request as *mut List).cast(),
                request.size,
            ))?;
            for option in [CHANGED, REFRESH] {
                checked(InternetSetOptionW(null_mut(), option, null_mut(), 0))?;
            }
        }
        Ok(())
    }
}

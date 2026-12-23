//! 模板仅改变固定端口绑定，不会重建系统代理。与原有入口共用生命周期锁、
//! 监听器预留和内核热重载，订阅刷新和智能切换不得插入预览复核与提交之间。

use super::*;
use crate::port_templates::{self as templates, Command};

impl CoreManager {
    pub(crate) fn effective_fixed_lan(&self, state: &AppState) -> bool {
        // 运行中调整过局域网开关但尚未重启时，按真正监听的范围预检和展示。
        self.applied
            .lock()
            .unwrap()
            .as_ref()
            .unwrap_or(state)
            .settings
            .allow_lan
    }

    pub(crate) fn port_templates(self: &Arc<Self>, request: Command) -> Result<Value, String> {
        let _lifecycle = self.lifecycle.lock().expect("lifecycle lock poisoned");
        let _writes = self.store.lock_writes();
        let mut state = self.store.data.write().expect("state lock poisoned");
        match request {
            Command::List => Ok(templates::list(&state)),
            Command::Preview { id } => {
                let review = templates::preview(&state, &id, self.effective_fixed_lan(&state))?;
                Ok(json!(review))
            }
            Command::Save { name, revision } => {
                let mut next = state.clone();
                let id = templates::save(&mut next, &name, &revision)?;
                self.store.prepare_snapshot(&next)?.commit()?;
                *state = next;
                Ok(json!({"id":id}))
            }
            Command::Remove { id } => {
                let mut next = state.clone();
                templates::remove(&mut next, &id)?;
                self.store.prepare_snapshot(&next)?.commit()?;
                *state = next;
                Ok(json!({"removed":true}))
            }
            Command::Apply {
                id,
                revision,
                start,
                consent,
            } => {
                // 不信任浏览器回传的端口清单。再次对当前状态解算、查占用、核对确认，
                // 仅从 Rust 侧持久化的模板构建目标状态。
                let review = templates::preview(&state, &id, self.effective_fixed_lan(&state))?;
                let mut next = state.clone();
                review.apply(&mut next, &revision, consent)?;
                let opening = start && !state.running;
                next.running |= opening;
                let running = next.running;
                let staged = self.store.prepare_snapshot(&next)?;
                if opening {
                    // start_locked 会在启动和失败回收时自行读取并锁定状态。先暂挂新绑定，
                    // 释放 data，再复用原启动过程。磁盘写入锁仍在手中，临时状态不会被保存。
                    next.running = false;
                    let prior = std::mem::replace(&mut *state, next);
                    drop(state);
                    if let Err(error) = self.start_locked().and_then(|()| staged.commit()) {
                        self.generation.fetch_add(1, Ordering::SeqCst);
                        self.stop_processes();
                        *self.store.data.write().unwrap() = prior;
                        return Err(error);
                    }
                } else {
                    let reload = state.running && fixed::changed(&state, &next);
                    if reload {
                        self.reload_fixed(&next)?;
                    }
                    if let Err(error) = staged.commit() {
                        // 临时文件已同步，但最后一次重命名仍可能失败（例如文件被锁定）。
                        // 先撤回运行中的配置；若旧监听无法恢复，宁可停止也绝不保留未确认的出口。
                        if reload && let Err(undo) = self.reload_fixed(&state) {
                            drop(state);
                            self.generation.fetch_add(1, Ordering::SeqCst);
                            self.stop_processes();
                            return Err(format!("{error}。端口回滚失败，已停止转发：{undo}"));
                        }
                        return Err(error);
                    }
                    *state = next;
                }
                self.store.log("[固定端口] 已应用端口模板");
                Ok(json!({"running":running}))
            }
        }
    }
}

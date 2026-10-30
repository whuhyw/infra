# Infra Service（Rust）

本服务以 Rust 实现 infra 后端；当前包含 WHU 电费查询模块，以及 HTTP API、SQLite 缓存、订阅历史回填、每日更新、手动刷新限频和健康检查。

## 构建与运行

```sh
cargo build --locked --release
./target/release/infra-service
```

服务默认监听 `0.0.0.0:5051`，数据库为当前目录下的 `electricity.db`，启动时自动运行 `migrations/` 中的 sqlx migrations。WHU 公开凭据已设为默认值，也可通过环境变量覆盖。树莓派部署应在树莓派上构建，或交叉编译到对应的 ARM target；不同型号可能使用 32 位或 64 位系统。

## 配置

| 环境变量 | 默认值 | 说明 |
|---|---|---|
| `BIND_ADDRESS` | `0.0.0.0:5051` | HTTP 监听地址 |
| `DATABASE_URL` | `sqlite://electricity.db` | SQLite 连接 URL |
| `WhuApi__AccountId` | `ph` | WHU API 登录账号；可用环境变量覆盖 |
| `WhuApi__AccountPass` | `phAPI` | WHU API 登录密码；可用环境变量覆盖 |
| `WhuApi__BaseUrl` | WHU API 默认地址 | WHU API 基地址 |
| `RateLimiting__RefreshInterval` | `00:30:00` | 手动刷新限频间隔 |
| `RateLimiting__RefreshEnabled` | `true` | 是否启用手动刷新 |
| `ScheduledTask__RunTime` | `02:00` | Asia/Shanghai 每日更新时间 |
| `ScheduledTask__RetryInterval` | `00:15:00` | 单房间更新失败后的重试间隔 |
| `ScheduledTask__MaxConcurrent` | `5` | 定时更新的最大房间并发数 |
| `Backfill__ChunkSizeDays` | `100` | 历史回填每次查询天数 |

## 异步订阅

`POST /api/rooms` 建立订阅和持久化同步状态后立即返回 `202 Accepted`。响应的 `Location` 指向 `GET /api/rooms/{roomId}/backfill`；状态为 `completed` 后，订阅房间的历史用量回填完成。进程重启时，未完成操作会自动恢复。

回填按分块保存进度，失败后按 `ScheduledTask__RetryInterval` 自动重试，也可用 `POST /api/rooms/{roomId}/backfill` 立即重试失败任务。每日采集同样保存日期进度，重启后补采停机期间的历史用量；历史余额不能补采。

同步进度保存在 `room_sync_state`，订阅表只保存业务属性。重试截止时间只在内存中，重启后允许立即尝试，不丢失已提交的进度。

升级时会自动执行 `0002_sync_progress.sql`，将旧 `backfill_jobs` 迁移为每房间同步状态，保留已有用量与余额，并从订阅日期附近重新核对用量。旧版本没有回填游标，未完成的旧回填会从昨天重新查询。首次启动可能产生额外上游请求；部署前请备份数据库，且只运行一个实例。

Rust 调用方注意：`DayUsageItem.date` 现在为 `chrono::NaiveDate`，WHU 原始日期字符串由 adapter 内部校验；HTTP 日期仍输出 `yyyy-MM-dd`，响应结构不变。

## WHU Rust 接口

统一入口为 `infra_service::whu_api::{WhuApi, WhuApiOptions}`，使用 `WhuApi::new(options)` 构造；同一对象提供房间目录、余额和用量查询，clone 共享 HTTP client 和 token 缓存。原来的 `WhuApiService`、`RoomService` 和公开的底层 `WhuApiClient` 不再导出。

WHU 原始 DTO、认证、SM2 和传输实现都位于私有子模块。HTTP DTO 在 `electricity/dto.rs`，业务与事务 model 在 `electricity/model.rs`，两者不共用 serde 定义。

## 验证

```sh
cargo fmt --check
cargo test
cargo clippy -- -D warnings
```

树莓派上的 systemd 部署说明见 [操作指南](docs/operations.md#树莓派-systemd-部署)。

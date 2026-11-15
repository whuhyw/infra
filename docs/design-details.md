# Design Details

## 架构总览

```mermaid
graph TB
    subgraph QQ[QQ Bot - 独立项目]
        Bot[QQ Bot]
    end

    subgraph IP[InformationProvider]
        direction TB
        API[Axum handlers<br/>/api/*]
        SL[Electricity application module]
        DB[(sqlx Store<br/>SQLite + migrations)]
        Worker[Owned background worker<br/>daily collection + backfill]
        Svc_Wha[WhuApi public interface<br/>private authentication + transport]

        API --> SL
        API --> DB
        Worker --> SL
        SL --> DB
        SL --> Svc_Wha
    end

    subgraph WHU[WHU API Server]
        WHU_Srv[zwhqbsd.whu.edu.cn]
    end

    Bot -- HTTP --> API
    Svc_Wha --> WHU_Srv
```

## 关键流程

### 订阅流程

1. QQ Bot 发送 `POST /api/rooms { "roomId": "xxx" }`
2. Axum handler 验证房间号，交给 `application::Electricity` 查询电表信息和余额
3. Store 在单个数据库事务中创建 Subscription、RoomSyncState 和初始 DailyBalanceRecord
4. 持久化成功后通知已有后台 worker，并返回 `202 Accepted`，`Location` 指向任务状态端点；handler 不创建 detached task
5. Backfill worker：
   - `chunkEnd` 从数据库恢复，新任务初始为订阅前一天
   - 每轮每房间最多处理一块，让其他房间和每日采集获得执行机会：
     - `chunkStart = chunkEnd - 99 days`（每块 100 天）
     - 调用 `GetMeterDayValue(meterId, chunkStart, chunkEnd)` 批量拉取
     - 返回空 → 已穷尽历史数据，查询余额并原子提交余额与 `completed` 状态
     - WHU 的明确无数据响应使用 `DayValues=null`、`Result=1`、内层 `Code="200"` 和提示“暂无该表具的日用量信息”；adapter 仅将这一已确认的响应转换为空集合，其他业务错误或畸形响应仍报错
     - 非空 → 以 `(RoomId, Date)` 唯一键 upsert，并在同一事务保存 `chunkEnd = 返回记录最早日期 - 1 day`，不假设上游返回整个范围
     - 失败 → 数据库保存安全提示，内存记录下次重试时间；重启不丢失已提交分块，但允许立即重试
6. 客户端通过 `GET /api/rooms/{roomId}/backfill` 查询任务状态

### 定时任务流程

1. Tokio worker 按 Asia/Shanghai 时区在凌晨 2:00 触发，也在启动时检查漏采；凌晨执行时间之前只追赶上一轮已到期任务
2. 从 RoomSyncState 的 `usage_through` 继续采集，分块追赶到该轮应采集的前一天
3. 每轮每房间最多一个分块，最多同时处理 5 个房间；数据、日期进度、当前余额在同一事务提交
4. `daily_completed_on` 标记已完成哪一天的调度，避免回填唤醒 worker 时重复调用已完成的每日采集
5. 失败后在内存中分别记录每日采集、历史回填的重试截止时间，并释放并发槽位；单房间等待不阻塞其他房间。重启时等待时间重置，不建立持久化任务队列
6. 成功的空范围代表该范围没有返回记录，不生成零值；停机期间的历史余额无法补造

## 模块与任务所有权

- `api.rs`：HTTP 参数、响应与只读查询；不实现同步循环。
- `dto.rs`：InformationProvider HTTP 请求、响应与 model 到 DTO 的转换；JSON 字段命名只在此处定义。
- `model.rs`：业务值与参与数据库事务的 Subscription、RoomSyncState、UsageRow、BalanceRow；不包含 serde 或 WHU 原始字段名。
- `application.rs`：复用原应用状态管理订阅、刷新、采集和回填，每房间共用一把锁，防止旧请求后提交覆盖较新结果。
- `store.rs`：SQL 和事务；趋势查询在同一读取事务内取得用量与余额。
- `whu_api.rs`：唯一 WHU 公开入口 `WhuApi`、配置及类型化返回值。内部 `directory` 和 `electricity` 直接实现其方法，不增加转发用的 service struct。
- `whu_api/`：私有 `client`、`crypto`、`token`、`transport` 及 WHU 原始 `dto`。校验响应状态、必填数据、有限数字和日期范围；返回 `NaiveDate`，不泄漏原始日期格式。
- 组合根先绑定监听端口，再启动唯一后台 worker；持有取消通道和任务句柄，观察异常退出，关闭时取消并等待。中断时每房间最多重做未提交的一个分块。

可见性只使用 `pub` 或默认私有。对外接口由私有 `mod` 和显式 `pub use` 控制；WHU client 和原始 DTO 不重新导出，不能从公开模块路径访问。

### 查询流程（余额/日用量/趋势）

1. QQ Bot 发送 GET 请求
2. handler 从 sqlx Store 读取数据
3. 有数据 → 200 + 数据
4. 无数据 → 404

## 限频实现

普通余额、日用量和趋势查询只访问本地数据库，不做请求限频。手动刷新会调用 WhuApi，限频状态保存在单进程内存中，按 `roomId` 限制刷新间隔；进程重启后限频记录会重置。该限制用于减少重复的手动刷新调用，不构成跨实例的全局 WhuApi 配额器。

## 配置

服务从环境变量读取 WHU 账号、SQLite URL、刷新限频间隔、调度时间、重试间隔、并发数和回填区间大小。变量名与默认值见 [Operations](./operations.md#配置)。

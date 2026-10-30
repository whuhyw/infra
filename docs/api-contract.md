# API Contract

**Base URL**: 由部署配置决定（默认 `http://localhost:5051`）
**Content-Type**: `application/json`

---

## 查询校区列表

```
GET /api/areas
```

用于 QQ 机器人交互式查找房间的第一步——用户选择校区。

响应 `200 OK`：
```json
[
    { "areaId": "0025", "areaName": "信息学部学生宿舍" },
    { "areaId": "0001", "areaName": "文理学部学生宿舍" },
    { "areaId": "0017", "areaName": "工学部学生宿舍" },
    { "areaId": "0023", "areaName": "医学部学生宿舍" }
]
```

---

## 查询宿舍楼列表

```
GET /api/areas/{areaId}/buildings
```

用于 QQ 机器人交互式查找房间的第二步——用户选择宿舍楼。

响应 `200 OK`：
```json
[
    { "architectureId": "000267", "architectureName": "信息学部19舍(西区C3)", "storyCount": 7 },
    { "architectureId": "000268", "architectureName": "信息学部20舍(西区C4)", "storyCount": 7 }
]
```

---

## 查询房间列表

```
GET /api/buildings/{buildingId}/rooms?floor={n}
```

用于 QQ 机器人交互式查找房间的第三步——用户选择楼层后展示房间列表。

参数：
| 参数 | 类型 | 必填 | 说明 |
|------|------|------|------|
| floor | int | 是 | 楼层号（1 开始） |

响应 `200 OK`：
```json
[
    { "roomNo": "50081020", "roomName": "601" },
    { "roomNo": "50081021", "roomName": "602" },
    { "roomNo": "50081022", "roomName": "603" }
]
```

---

## 订阅房间

```
POST /api/rooms
```

请求体：
```json
{
    "roomId": "123456"
}
```

响应 `202 Accepted`：
```json
{
    "roomId": "123456",
    "roomName": "枫园14舍-316",
    "subscribedAt": "2026-07-29T10:00:00Z",
    "balance": 50.75,
    "backfillStatus": "pending"
}
```

响应头 `Location` 指向 `/api/rooms/{roomId}/backfill`。当前余额立即查询并写入数据库；历史用量回填在后台异步执行。客户端应轮询任务状态，状态为 `completed` 后再查询完整历史数据。

响应 `409 Conflict`（已订阅）：
```json
{
    "error": "该房间已订阅"
}
```

**说明**：
- 触发回填：从昨日开始按 100 天分块批量回溯 `GetMeterDayValue`，直到 API 返回空
- 订阅时立即调用 `GetReserve` 记录初始余额；回填完成后再次刷新余额快照
- 回填任务持久化；服务重启后会恢复未完成任务

---

## 查询回填状态

```
GET /api/rooms/{roomId}/backfill
```

响应 `200 OK`：
```json
{
    "roomId": "123456",
    "status": "running",
    "startedAt": "2026-07-29T10:00:00Z",
    "updatedAt": "2026-07-29T10:01:00Z",
    "error": null
}
```

`status` 为 `pending`、`running`、`completed` 或 `failed`。房间没有订阅或回填记录时返回 `404`。

每个分块提交后保存回溯日期，下一块继续执行；`pending` 也可能表示已完成部分分块。失败保留进度并按配置间隔自动重试，`error` 只包含可公开的提示，不返回上游或数据库原始错误。

进度保存在每房间的同步状态中，重试等待只保存在内存；服务重启后未完成的回填允许立即尝试，不必等待重启前的重试截止时间。

### 立即重试失败的回填

```
POST /api/rooms/{roomId}/backfill
```

失败任务重新排队并返回 `202 Accepted`（无响应体）。未订阅返回 `404`；任务不是 `failed` 时返回 `409`。此操作不重新订阅、不清空已有数据，也不从头回填。

---

## 查询余额

```
GET /api/rooms/{roomId}/balance
```

响应 `200 OK`：
```json
{
    "roomId": "123456",
    "balance": 50.75,
    "date": "2026-07-29"
}
```

响应 `404 Not Found`（无数据）：
```json
{
    "error": "暂无该房间的余额数据"
}
```

**说明**：
- 只读数据库，不调 WhuApi
- 返回最近一条余额记录

---

## 查询日用量

```
GET /api/rooms/{roomId}/daily-usage?date=2026-07-28
```

参数：
| 参数 | 类型 | 必填 | 说明 |
|------|------|------|------|
| date | string | 是 | 日期，格式 `yyyy-MM-dd`。不能查询未来日期。 |

响应 `200 OK`：
```json
{
    "roomId": "123456",
    "date": "2026-07-28",
    "usage": 12.5,
    "cost": 6.75
}
```

响应 `404 Not Found`：
```json
{
    "error": "暂无该日期的用量数据"
}
```

**说明**：
- 只读数据库，不调 WhuApi

---

## 查询趋势区间

```
GET /api/rooms/{roomId}/trend?startDate=2026-07-01&endDate=2026-07-28
```

参数：
| 参数 | 类型 | 必填 | 说明 |
|------|------|------|------|
| startDate | string | 是 | 开始日期，格式 `yyyy-MM-dd` |
| endDate | string | 是 | 结束日期，格式 `yyyy-MM-dd` |

响应 `200 OK`：
```json
{
    "roomId": "123456",
    "startDate": "2026-07-01",
    "endDate": "2026-07-28",
    "usage": [
        { "date": "2026-07-01", "value": 10.2 },
        { "date": "2026-07-02", "value": 8.5 }
    ],
    "cost": [
        { "date": "2026-07-01", "value": 5.51 },
        { "date": "2026-07-02", "value": 4.59 }
    ],
    "balance": [
        { "date": "2026-07-01", "value": 100.0 },
        { "date": "2026-07-02", "value": 95.0 }
    ]
}
```

**说明**：
- 三个数组始终同时返回，即使某个数组为空
- 缺失日期的值：跳过的日期不出现在对应数组中
- 只读数据库，不调 WhuApi
- 用量、金额和余额来自同一个数据库读取快照

---

## 手动刷新

```
POST /api/rooms/{roomId}/refresh
```

响应 `200 OK`：
```json
{
    "roomId": "123456",
    "balance": 48.5,
    "usage": {
        "date": "2026-07-29",
        "usage": 11.3,
        "cost": 6.10
    }
}
```

当天用量尚未由 WHU 返回时，刷新响应中的 `usage` 为 `null`，余额仍会更新。

响应 `429 Too Many Requests`：
```json
{
    "error": "刷新过于频繁，请稍后重试"
}
```

响应 `503 Service Unavailable`（刷新功能已关闭）：
```json
{
    "error": "刷新功能已关闭"
}
```

**说明**：
- 调用 `GetReserve` + 当天 `GetMeterDayValue` 并写入 DB
- 限频：1 次/30 分钟/房间
- 可在配置中完全关闭刷新功能
- 余额与当天用量校验成功后在同一个事务提交，失败不会只更新其中一部分
- 上游调用失败仍消耗本次刷新额度，避免持续失败时反复请求 WHU；同一房间的刷新、回填和每日采集串行执行

---

## 错误响应格式

所有端点使用一致的错误格式：

```json
{
    "error": "描述错误原因"
}
```

HTTP 状态码：
| 状态码 | 含义 |
|--------|------|
| 200 | 成功 |
| 202 | 请求已接受，异步回填任务已创建 |
| 400 | 请求参数错误（日期格式错误等） |
| 404 | 数据不存在 |
| 409 | 资源冲突（如重复订阅） |
| 429 | 超过频率限制 |
| 500 | 本地数据库或内部错误 |
| 502 | WHU 上游服务调用失败 |
| 503 | 功能不可用（如刷新功能已关闭） |

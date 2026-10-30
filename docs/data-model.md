# Data Model

## 实体关系

```
┌──────────────┐       ┌───────────────────┐
│  Subscription│       │ DailyUsageRecord  │
├──────────────┤       ├───────────────────┤
│ PK RoomId    │       │ PK Id             │
│    RoomName  │       │ FK RoomId         │
│    SubAt     │       │    Date (yyyy-MM-dd)
└──────┬───────┘       │    Usage (度)     │
       │               │    Cost (元)      │
       │               └─────────┬─────────┘
       │                         │
       │               ┌─────────▼─────────┐
       │               │DailyBalanceRecord │
       │               ├───────────────────┤
       └──────────────►│ PK Id             │
                       │ FK RoomId         │
                       │    Date (yyyy-MM-dd)
                       │    Balance (元)   │
                       └───────────────────┘
```

## 表结构

### Subscription

追踪需要定时更新的房间。

| Column | Type | Constraints | Description |
|--------|------|-------------|-------------|
| RoomId | TEXT | PK | 房间号，纯数字字符串（可能有前导零） |
| RoomName | TEXT | NOT NULL | 房间名称，如"枫园14舍-316" |
| MeterId | TEXT | NOT NULL | 房间电表编号 |
| SubscribedAt | TEXT | NOT NULL | ISO 8601 订阅时间戳 |

**用途**: 定时任务遍历此表确定要更新的房间列表。

### DailyUsageRecord

缓存的每日用电量数据。

| Column | Type | Constraints | Description |
|--------|------|-------------|-------------|
| Id | INTEGER | PK AUTOINCREMENT | 自增主键 |
| RoomId | TEXT | NOT NULL, FK → Subscription | 房间号 |
| Date | TEXT | NOT NULL | 日期，格式 `yyyy-MM-dd` |
| Usage | REAL | NOT NULL | 日用电量，单位：度（kWh） |
| Cost | REAL | NOT NULL | 日电费，单位：元 |

**唯一索引**: `(RoomId, Date)`
**用途**: 供日用量查询和趋势图中的用电量/金额曲线使用。

### DailyBalanceRecord

缓存的每日余额快照。

| Column | Type | Constraints | Description |
|--------|------|-------------|-------------|
| Id | INTEGER | PK AUTOINCREMENT | 自增主键 |
| RoomId | TEXT | NOT NULL, FK → Subscription | 房间号 |
| Date | TEXT | NOT NULL | 日期，格式 `yyyy-MM-dd` |
| Balance | REAL | NOT NULL | 余额，单位：元 |

**唯一索引**: `(RoomId, Date)`
**用途**: 供余额趋势图使用。

### RoomSyncState (`room_sync_state`)

每个订阅房间恰好一条同步状态，不是任务队列，没有自增任务 ID 或任务历史。订阅、同步状态与初始余额在同一事务创建。

| Column | Type | Constraints | Description |
|--------|------|-------------|-------------|
| room_id | TEXT | PK, NOT NULL, FK → subscriptions | 房间号，删除订阅时级联删除 |
| usage_through | TEXT | NULL | 每日采集已成功查询的用量范围终点，`yyyy-MM-dd` |
| daily_completed_on | TEXT | NULL | 已完成的调度日期，区别于用量日期 |
| backfill_next_end | TEXT | NULL | 下一历史回填分块的终止日期，与该块数据原子提交 |
| backfill_status | TEXT | NOT NULL, DEFAULT pending, CHECK | 仅允许 `pending/running/completed/failed` |
| backfill_started_at | TEXT | NULL | 回填首次执行时间 |
| backfill_updated_at | TEXT | NOT NULL | 回填最近状态更新时间 |
| backfill_error | TEXT | NULL | 可公开的失败提示，不存原始诊断 |

回填状态供 `GET /api/rooms/{roomId}/backfill` 查询，响应结构不变。失败时保留已提交的进度，失败回填可通过同一路径的 POST 立即重试。

下一次重试时间只保存在进程内存中，每日采集和历史回填各自计时。重启后丢弃等待时间，未完成操作允许立即尝试，但不丢失数据库进度。数据库不包含 `retry_after` 字段。

`0002_sync_progress.sql` 将旧 `backfill_jobs` 状态迁入此表后删除旧表。已完成回填保持完成；旧版本未保存游标，因此旧的未完成回填升级后从昨天重新查询一次。所有已有用量和余额记录保留。

## 数据流

```
WhuApi
  │
  ├── 订阅回填 ──► DailyUsageRecord (100天分块批量回溯)
  │
  ├── 定时任务 ──► DailyUsageRecord (追赶进度至前一天)
  │           ──► DailyBalanceRecord (当前余额)
  │
  └── 主动刷新 ──► DailyUsageRecord (当天)
              ──► DailyBalanceRecord (当前余额)

用户查询 ──► 只读 DailyUsageRecord / DailyBalanceRecord
```

## 约束

- RoomId 在所有表之间一致，由 Subscription 表保证存在
- 同一房号同一天不会产生两条 DailyUsageRecord
- 余额趋势区间查询的缺失日期 = 无数据（不会补默认值）

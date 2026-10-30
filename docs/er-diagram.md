# Entity-Relationship Diagram

```mermaid
erDiagram
    Subscription {
        string RoomId PK "房间号"
        string RoomName "房间名称"
        string MeterId "电表编号"
        string SubscribedAt "订阅时间"
    }

    DailyUsageRecord {
        int Id PK "自增ID"
        string RoomId FK "房间号"
        string Date "日期 (yyyy-MM-dd)"
        decimal Usage "日用电量(度)"
        decimal Cost "日电费(元)"
    }

    DailyBalanceRecord {
        int Id PK "自增ID"
        string RoomId FK "房间号"
        string Date "日期 (yyyy-MM-dd)"
        decimal Balance "余额(元)"
    }

    RoomSyncState {
        string room_id PK,FK "房间号"
        string usage_through "每日采集范围终点"
        string daily_completed_on "已完成的调度日期"
        string backfill_next_end "下一历史回填终止日期"
        string backfill_status "回填状态"
        string backfill_started_at "首次回填时间"
        string backfill_updated_at "回填状态更新时间"
        string backfill_error "安全错误提示"
    }

    Subscription ||--o{ DailyUsageRecord : "包含"
    Subscription ||--o{ DailyBalanceRecord : "包含"
    Subscription ||--|| RoomSyncState : "同步进度"
```

## 说明

- **Subscription** 与 **DailyUsageRecord** 是 1:N 关系：一个房间有多天的用电记录
- **Subscription** 与 **DailyBalanceRecord** 是 1:N 关系：一个房间有多天的余额快照
- **DailyUsageRecord** 和 **DailyBalanceRecord** 之间无直接关联，它们通过 `RoomId` 和 `Date` 在应用层联合
- **RoomSyncState** 持久化进度，不持久化重试等待时间，也不记录任务历史

## 索引

| 表 | 索引字段 | 目的 |
|---|---|---|
| DailyUsageRecord | (RoomId, Date) UNIQUE | 阻止重复数据，加速按房号+日期查询 |
| DailyUsageRecord | (RoomId, Date) | 加速区间范围查询 |
| DailyBalanceRecord | (RoomId, Date) UNIQUE | 阻止重复数据，加速趋势区间查询 |
| DailyBalanceRecord | (RoomId, Date) | 显式区间索引，与唯一索引存在重复 |
| RoomSyncState | (room_id) PRIMARY KEY | 每房间唯一状态 |

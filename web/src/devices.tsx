import type { AdminMember, Device } from './api'
import { age, dateTime, Empty, osLabel, Table, useClock } from './ui'

export function DeviceList({ devices, staleMinutes, members }: {
  devices: Device[]; staleMinutes: number; members?: AdminMember[]
}) {
  const now = useClock()
  if (devices.length === 0) return <Empty>暂无设备上报心跳</Empty>

  const membersById = new Map(members?.map((member) => [member.id, member]))
  const columns = ['设备', ...(members ? ['成员'] : []), '系统', '版本', '类型', '状态', '最后心跳']
  return <>
    <p className="muted">心跳超时阈值 {staleMinutes} 分钟</p>
    <Table columns={columns}>
      {devices.map((device) => {
        const member = membersById.get(device.member_id)
        const fresh = now - device.last_seen_at <= staleMinutes * 60
        const healthy = member?.enabled !== false && fresh
        const status = member?.enabled === false ? '已停用' : fresh ? '在线' : '心跳超时'
        return <tr key={device.id}>
          <th scope="row" title={device.id}>{device.device_name}</th>
          {members && <td>{member?.name ?? device.member_id}</td>}
          <td>{osLabel[device.os]}</td><td>{device.agent_version}</td><td>{device.is_quota_probe ? '额度探针' : '用量采集'}</td>
          <td><span className={`status ${healthy ? 'healthy' : 'warning'}`}>{status}</span></td>
          <td title={dateTime(device.last_seen_at)}>{age(device.last_seen_at, now)} 分钟前</td>
        </tr>
      })}
    </Table>
  </>
}

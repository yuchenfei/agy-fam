import { api, type AdminMember, type Device } from './api'
import { age, Copy, dateTime, Empty, LoadState, osLabel, Table, useClock, useResource } from './ui'

export function Install({ expired }: { expired: () => void }) {
  const { data, error, retry } = useResource(api.guide, expired)
  if (!data) return <LoadState error={error} retry={retry} />
  const commands = [
    { os: 'macOS', shell: '终端', command: data.macos_command },
    { os: 'Linux', shell: '终端', command: data.linux_command },
    { os: 'Windows', shell: 'PowerShell', command: data.windows_command },
  ]
  const commonCommands = [
    ['Ubuntu / Linux 探针模式安装', `${data.linux_command} -s -- --probe`],
    ['查看客户端状态', '~/.local/bin/agy-agent status'],
    ['手动同步', '~/.local/bin/agy-agent sync'],
    ['查看配置', '~/.local/bin/agy-agent config show'],
    ['自定义 Magpie 用量文件路径', '~/.local/bin/agy-agent config set magpie_usage <路径>'],
    ['设置 Magpie 账号白名单', '~/.local/bin/agy-agent config set magpie_accounts <标签>'],
    ['自定义 T3 Code 数据根目录（可选）', '~/.local/bin/agy-agent config set t3_home <路径>'],
    ['开启额度探针（关闭时改用 false）', '~/.local/bin/agy-agent config set probe true'],
    ['开启管理员 Hermes 独立试点统计', '~/.local/bin/agy-agent config set hermes_pilot true'],
    ['关闭本机自动更新（可选）', '~/.local/bin/agy-agent config set auto_update false'],
    ['手动更新客户端', '~/.local/bin/agy-agent update'],
    ['卸载清理', '~/.local/bin/agy-agent uninstall'],
  ]
  return <div className="stack">
    <p className="muted">在新设备上运行对应命令，并按提示输入管理员发放的设备上报 Token。</p>
    {commands.map(({ os, shell, command }) => <section className="panel" key={os}>
      <div className="section-heading"><div><h2>{os}</h2><p className="muted">{shell}</p></div><Copy text={command} /></div>
      <pre><code>{command}</code></pre>
    </section>)}
    <section className="panel" aria-labelledby="common-commands-title">
      <h2 id="common-commands-title">常用命令与基础用法</h2>
      <p className="muted mt-2">以下命令适用于 macOS 和 Linux，探针安装示例面向 Ubuntu / Linux。查看或修改本机配置无需重新输入 Token。</p>
      <p className="muted mt-2">默认自动采集原生 <code>agy</code>、Magpie（<code>agy-cli</code> / <code>agy-tui</code>）和 T3 Code 用量。</p>
      <p className="muted mt-2">从 v0.4.0 起，客户端默认开启静默自动更新。管理员可全局暂停，你也可以只关闭本机的自动更新。</p>
      <dl className="mt-4 grid gap-3">
        {commonCommands.map(([label, command]) => <div className="grid gap-1" key={command}>
          <dt className="font-semibold">{label}</dt>
          <dd><pre><code>{command}</code></pre></dd>
        </div>)}
      </dl>
    </section>
  </div>
}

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

// 记录一次机器负载：CPU 占用和可用物理内存。Windows 上 os.loadavg() 恒为 0，
// 所以 CPU 用 os.cpus() 在 250 ms 间隔内取两次算忙碌比例。
// Record one machine-load sample: CPU usage and free physical memory.
// On Windows os.loadavg() is always 0, so CPU is derived from two os.cpus()
// snapshots 250 ms apart.
const os = require("os");

function cpuTimes() {
  let idle = 0;
  let total = 0;
  for (const cpu of os.cpus()) {
    idle += cpu.times.idle;
    for (const value of Object.values(cpu.times)) total += value;
  }
  return { idle, total };
}

const label = process.argv[2] || "sample";
const before = cpuTimes();
setTimeout(() => {
  const after = cpuTimes();
  const dt = after.total - before.total;
  const di = after.idle - before.idle;
  const cpu = dt > 0 ? 100 * (1 - di / dt) : 0;
  const freeGb = os.freemem() / 1024 ** 3;
  const totalGb = os.totalmem() / 1024 ** 3;
  console.log(
    `${label} cpu_pct=${cpu.toFixed(1)} free_gb=${freeGb.toFixed(1)} total_gb=${totalGb.toFixed(1)}`,
  );
}, 250);

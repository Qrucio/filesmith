interface Device {
  hardwareConcurrency?: number;
  deviceMemory?: number;
  userAgent?: string;
  userAgentData?: { mobile: boolean };
}

// Available inside both the window and dedicated workers. Memory hints are
// coarse and optional. The budget covers concurrent pixel buffers only.
export function pdfResources(device: Device) {
  const cores = device.hardwareConcurrency || 4;
  const mobile = device.userAgentData?.mobile || /Android|iPhone|iPad|Mobile/i.test(device.userAgent ?? "");
  const memory = device.deviceMemory || Infinity;
  const low = memory <= 2 || cores <= 2;
  const constrained = low || mobile || memory <= 4;
  const maxJobs = low ? 1 : constrained ? 3 : 10;
  return {
    constrained,
    pixelBytes: (low ? 32 : constrained ? 64 : 192) * 1024 * 1024,
    encoders: Math.max(1, Math.min(maxJobs, Math.floor(cores * 0.75))),
    renderers: Math.max(1, Math.min(constrained ? 2 : 4, maxJobs, Math.floor(cores / 2))),
  };
}

type Tone = 'amber' | 'teal' | 'danger' | 'warn' | 'info' | 'violet' | 'mute';

/** Map qbittorrent-ish torrent state -> tone + zh label. */
export function stateMeta(state: string): { tone: Tone; label: string } {
  const s = state.toLowerCase();
  if (s.includes('error') || s.includes('missing')) return { tone: 'danger', label: state };
  if (s.includes('paused') || s.includes('stopped')) return { tone: 'mute', label: state };
  if (s.includes('stalled')) return { tone: 'warn', label: state };
  if (s.includes('uploading') || s === 'forcedup') return { tone: 'teal', label: state };
  if (s.includes('downloading')) return { tone: 'info', label: state };
  if (s.includes('checking') || s.includes('moving') || s.includes('queued'))
    return { tone: 'violet', label: state };
  return { tone: 'mute', label: state };
}

export function logTone(level: string): Tone {
  const l = level.toLowerCase();
  if (l.startsWith('err') || l === 'fatal') return 'danger';
  if (l.startsWith('warn')) return 'warn';
  if (l === 'debug' || l === 'trace') return 'mute';
  return 'info';
}

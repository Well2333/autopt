<script lang="ts">
  import type { Snippet } from 'svelte';
  interface Props {
    tone?: 'amber' | 'teal' | 'danger' | 'warn' | 'info' | 'violet' | 'mute';
    dot?: boolean;
    children: Snippet;
  }
  let { tone = 'mute', dot = false, children }: Props = $props();
  const map = {
    amber: 'b-amber',
    teal: 'b-teal',
    danger: 'b-danger',
    warn: 'b-warn',
    info: 'b-info',
    violet: 'b-violet',
    mute: 'b-mute',
  };
</script>

<span class="badge {map[tone]}" class:badge-dot={dot}>{@render children()}</span>

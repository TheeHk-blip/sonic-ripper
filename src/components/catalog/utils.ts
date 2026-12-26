export function statusBadgeClass(status: string): string {
  switch (status) {
    case 'downloaded':
    case 'on_disk':
      return 'bg-olive/50 text-gold border border-olive';
    case 'album_track':
    case 'skipped_variant':
      return 'bg-charcoal text-cream/70 border border-olive/40';
    case 'failed':
    case 'unresolved':
      return 'bg-rust/30 text-cream border border-rust';
    case 'downloading':
      return 'bg-gold/25 text-gold border border-gold';
    default:
      return 'bg-charcoal/80 text-cream/80 border border-cream/20';
  }
}

export function formatStatusLabel(status: string): string {
  switch (status) {
    case 'on_disk':
      return 'On Disk';
    case 'downloaded':
      return 'Downloaded';
    case 'album_track':
      return 'In Album';
    case 'skipped_variant':
      return 'Skipped';
    case 'failed':
      return 'Failed';
    case 'unresolved':
      return 'Unresolved';
    case 'downloading':
      return 'Downloading';
    case 'cancelled':
      return 'Cancelled';
    default:
      return 'Pending';
  }
}

import { useEffect, useState } from "react";
import { Entry, photoBytes } from "./api";
import { photoType } from "./format";

/** Preview of the one selected photo. Nothing is read until it is selected. */
export function PhotoPreview({ entry, serial }: { entry: Entry; serial: string | null }) {
  const [url, setUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    let made: string | null = null;
    // Wait a moment so clicking through a list does not fetch every photo.
    const timer = setTimeout(async () => {
      try {
        const bytes = await photoBytes(serial, entry);
        if (!active) return;
        made = URL.createObjectURL(new Blob([bytes], { type: photoType(entry.name) }));
        setUrl(made);
      } catch (e) {
        if (active) setError(String(e));
      }
    }, 200);
    return () => {
      active = false;
      clearTimeout(timer);
      if (made) URL.revokeObjectURL(made);
    };
  }, [entry.path, entry.mtime, serial]);

  return (
    <div className="photo-preview">
      {error ? (
        <span className="muted">{error}</span>
      ) : url ? (
        <img src={url} alt={entry.name} onError={() => setError("Bu fotoğraf biçimi önizlenemiyor, ama kopyalanabilir.")} />
      ) : (
        <span className="muted">Önizleme yükleniyor…</span>
      )}
    </div>
  );
}

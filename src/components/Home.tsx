import { categories } from "../categories/registry";
import { Updates } from "./Updates";

export function Home({ onOpen }: { onOpen: (id: string) => void }) {
  return (
    <>
      <h1 className="page-title">Ne yapmak istiyorsun?</h1>
      <p className="page-subtitle">Bir kategori seç. Dosyaların yalnızca kendi cihazlarında kalır.</p>
      <div className="card-grid">
        {categories.map((c) => (
          <button
            key={c.id}
            className="category-card"
            disabled={!c.component}
            onClick={() => onOpen(c.id)}
          >
            <span className="icon">{c.icon}</span>
            <span className="title">{c.title}</span>
            <span className="desc">{c.description}</span>
            {!c.component && <span className="badge">Yakında</span>}
          </button>
        ))}
      </div>
      <Updates />
    </>
  );
}

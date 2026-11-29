export function Card({ title }: { title: string }) {
  return <div className="card" onClick={() => open(title)}>{title}</div>
}

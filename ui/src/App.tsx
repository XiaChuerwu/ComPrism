export function App() {
  return (
    <main className="flex min-h-screen items-center justify-center p-6">
      <section className="w-full max-w-md rounded-2xl border border-slate-300/60 bg-white/75 p-6 shadow-sm backdrop-blur-md dark:border-slate-700/60 dark:bg-slate-900/75">
        <div className="flex items-center justify-between gap-3">
          <h1 className="text-xl font-semibold tracking-tight text-slate-900 dark:text-slate-100">
            ComPrism
          </h1>
          <span className="rounded-full border border-emerald-500/30 bg-emerald-500/10 px-2.5 py-0.5 text-xs font-medium text-emerald-700 dark:text-emerald-300">
            Phase 0 Scaffold
          </span>
        </div>
        <p className="mt-3 text-sm leading-6 text-slate-600 dark:text-slate-300">
          Frontend workspace initialized with React 19, TypeScript, Vite,
          Tailwind CSS, and Tauri v2 API bindings.
        </p>
      </section>
    </main>
  );
}

export default App;

import { ReactNode } from 'react';
import LogPanel from './components/LogPanel';
import TitleBar from './components/Titlebar';

function Layout({ children }: { children: ReactNode }) {
  return (
    <div className="flex flex-col h-screen w-full overflow-hidden">
      <TitleBar />
      <div className="h-15 shrink-0" />
      <div className="flex flex-col lg:flex-row flex-1 min-h-0 lg:items-stretch overflow-y-auto lg:overflow-hidden gap-2.5 p-2.5">
        <main className="min-h-[70vh] lg:min-h-0 lg:min-w-0 lg:flex-1 flex flex-col">
          {children}
        </main>
        <LogPanel />
      </div>
    </div>
  );
}

export default Layout;

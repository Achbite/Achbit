import { createContext, useContext, useCallback, useState, type ReactNode } from 'react';

// Keep graph scrolling independent from the conversation's tail and restored reading position.
type Dock = { sessionId: string; element: HTMLDivElement };
export const SideBySide = createContext(false);
export const GraphTarget = createContext<Dock | null>(null);
export const ActiveGraphSession=createContext<string|null>(null);
export const SetActiveGraphSession=createContext<(id:string|null)=>void>(()=>{});
const SetTarget = createContext<(dock: Dock | null) => void>(() => {});

export function TeamGraphRegion({children}:{children:ReactNode}) {
  const [dock, setDock] = useState<Dock | null>(null);
  const [shown,setShown]=useState<string|null>(null);
  return <SetTarget.Provider value={setDock}><GraphTarget.Provider value={dock}>
    <SetActiveGraphSession.Provider value={setShown}><ActiveGraphSession.Provider value={shown}>
      {children}
    </ActiveGraphSession.Provider></SetActiveGraphSession.Provider>
  </GraphTarget.Provider></SetTarget.Provider>;
}

export function TeamGraphOutlet({sessionId}:{sessionId:string}) {
  const setDock = useContext(SetTarget);
  const ref = useCallback((element: HTMLDivElement | null) =>
    setDock(element ? {sessionId, element} : null),[setDock,sessionId]);
  return <div ref={ref} className="team-graph-outlet"/>;
}

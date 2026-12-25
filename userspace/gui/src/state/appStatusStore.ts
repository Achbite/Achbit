/**
 * Application runtime status.
 * Zustand owns the API connection state.
 */
import { createContext, useContext } from 'react';
import { create } from 'zustand';
import type { ConnectionStatus, AppStatusState } from '../types/ui';

// Renew remote reads when either the SSH tunnel or the Host changes, without
// remounting the workbench and discarding in-memory edits or failed submissions.
export const RemoteConnectionId = createContext<string | null>(null);
export const useRemoteConnectionId = () => useContext(RemoteConnectionId);

interface AppStatusActions {
  setApiStatus: (status: ConnectionStatus) => void;
  setServerVersion: (version: string) => void;
  setErrorMessage: (message: string | undefined) => void;
}

const useAppStatusStore = create<AppStatusState & AppStatusActions>((set) => ({
  apiStatus: 'checking' as ConnectionStatus,
  serverVersion: undefined,
  errorMessage: undefined,
  setApiStatus: (status) => set({ apiStatus: status }),
  setServerVersion: (version) => set({ serverVersion: version }),
  setErrorMessage: (message) => set({ errorMessage: message }),
}));

export default useAppStatusStore;

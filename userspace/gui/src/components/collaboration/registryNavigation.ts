import { createContext } from 'react';

export const RegistryNavigation = createContext<(() => void) | null>(null);

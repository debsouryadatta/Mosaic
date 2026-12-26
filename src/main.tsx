import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import App from './App';
import { startMosaicStore } from './store/useMosaicStore';
import './styles/tokens.css';
import './styles/app.css';

void startMosaicStore();

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);

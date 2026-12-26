import React from 'react';
import ReactDOM from 'react-dom/client';
import App from './App';
import './App.css';
import Layout from './Layout';
import { AppSettingsProvider } from './context/AppSettingsContext';

ReactDOM.createRoot(document.getElementById('root') as HTMLElement).render(
  <React.StrictMode>
    <AppSettingsProvider>
      <Layout>
        <App />
      </Layout>
    </AppSettingsProvider>
  </React.StrictMode>
);

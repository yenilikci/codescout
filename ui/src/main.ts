import { createApp } from '@usevibejs/ui';
import App from './App.vibe';
import { API, createApi } from './api.ts';
import './style.css';

const dark = window.matchMedia('(prefers-color-scheme: dark)');
const applyTheme = () => document.documentElement.classList.toggle('dark', dark.matches);
dark.addEventListener('change', applyTheme);
applyTheme();

createApp(App).provide(API, createApi()).mount('#app');

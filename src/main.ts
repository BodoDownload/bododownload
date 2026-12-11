import { mount } from 'svelte';
import App from './App.svelte';
import './app.css';
import './phone.css';

const target = document.getElementById('app');
if (target) {
  mount(App, { target });
  target.querySelector('[data-startup]')?.remove();
}

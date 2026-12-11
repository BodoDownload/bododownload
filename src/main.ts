import { mount } from 'svelte';
import App from './App.svelte';
import './flow.css';

const target = document.getElementById('app');
if (target) {
  mount(App, { target });
  target.querySelector('[data-startup]')?.remove();
}

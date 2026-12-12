import { mount } from 'svelte';
import App from './app/App.svelte';
import '$lib/design/flow.css';

const target = document.getElementById('app');
if (target) {
  mount(App, { target });
  target.querySelector('[data-startup]')?.remove();
}

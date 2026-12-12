// Base styles first: app and component styles build on them and may override them.
import '$lib/design/base.css';
import { mount } from 'svelte';
import App from './app/App.svelte';

const target = document.getElementById('app');
if (target) {
  mount(App, { target });
  target.querySelector('[data-startup]')?.remove();
}

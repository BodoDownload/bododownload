// Base styles first: app and component styles build on them and may override them.
import '$lib/design/base.css';
import { mount } from 'svelte';
import { installTooltips } from '$lib/ui/tooltip';
import App from './app/App.svelte';
import OfferWindow from './features/offer/OfferWindow.svelte';

const target = document.getElementById('app');
if (target) {
  // index.html#offer is the small window a browser download opens in.
  mount(location.hash === '#offer' ? OfferWindow : App, { target });
  target.querySelector('[data-startup]')?.remove();
}
installTooltips();

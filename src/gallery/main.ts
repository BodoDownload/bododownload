// Dev-only component gallery: `pnpm dev`, then open /gallery.html. Not part of the app build.
import '$lib/design/base.css';
import { mount } from 'svelte';
import Gallery from './Gallery.svelte';

const target = document.getElementById('gallery');
if (target) mount(Gallery, { target });

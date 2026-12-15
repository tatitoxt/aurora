import "@testing-library/jest-dom/vitest";

// jsdom does not implement scrolling APIs.
Element.prototype.scrollIntoView ??= () => {};

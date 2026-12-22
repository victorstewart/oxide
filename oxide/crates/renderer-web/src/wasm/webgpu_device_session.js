const STATE_SYMBOL = Symbol.for("oxide.renderer-web.webgpu-device-session.state");
const SNAPSHOT_SYMBOL = Symbol.for("oxide.renderer-web.webgpu-device-session.snapshot.v1");
const SHUTDOWN_SYMBOL = Symbol.for("oxide.renderer-web.webgpu-device-session.shutdown.v1");
const MODULE_TOKEN = Object.freeze({});
const PROTOCOL_VERSION = 10;
const PRESENT_TIMEOUT_MS = 100;

function snapshot(state)
{
   return Object.freeze({
      protocol_version: PROTOCOL_VERSION,
      renderer_lease_count: state.rendererLeaseCount,
      pending_renderer_initialization_count: state.pendingRendererInitializationCount,
      incompatible_module_failure_count: state.incompatibleModuleFailureCount,
      session_shutdown_count: state.sessionShutdownCount,
      closed: state.closed,
   });
}

function finishInitialization(state, lease, drewFrame)
{
   if (!lease || lease.initializationFinished) {
      return;
   }
   lease.initializationFinished = true;
   state.pendingRendererInitializationCount = Math.max(
      0,
      state.pendingRendererInitializationCount - 1,
   );
   lease.finish(drewFrame);
}

// Resolves once the frame that a page just drew has reached the screen, or at
// once where nothing presents.
function framePresented()
{
   if (typeof requestAnimationFrame !== "function" || globalThis.document?.visibilityState !== "visible") {
      return Promise.resolve();
   }
   return new Promise((resolve) => {
      setTimeout(resolve, PRESENT_TIMEOUT_MS);
      requestAnimationFrame(() => setTimeout(resolve, 0));
   });
}

function shutdown(state)
{
   if (state.closed) {
      return snapshot(state);
   }
   state.closed = true;
   state.sessionShutdownCount += 1;
   for (const lease of state.leases) {
      finishInitialization(state, lease, false);
   }
   return snapshot(state);
}

function createState()
{
   const state = {
      protocolVersion: PROTOCOL_VERSION,
      moduleOwnerToken: null,
      rendererLeaseCount: 0,
      pendingRendererInitializationCount: 0,
      incompatibleModuleFailureCount: 0,
      sessionShutdownCount: 0,
      closed: false,
      initializationTail: Promise.resolve(),
      leases: new Set(),
   };
   Object.defineProperty(globalThis, STATE_SYMBOL, {
      value: state,
      configurable: false,
      enumerable: false,
      writable: false,
   });
   Object.defineProperty(globalThis, SNAPSHOT_SYMBOL, {
      value: () => snapshot(state),
      configurable: false,
      enumerable: false,
      writable: false,
   });
   Object.defineProperty(globalThis, SHUTDOWN_SYMBOL, {
      value: () => shutdown(state),
      configurable: false,
      enumerable: false,
      writable: false,
   });
   if (typeof globalThis.addEventListener === "function") {
      globalThis.addEventListener("pagehide", (event) => {
         if (!event.persisted) {
            shutdown(state);
         }
      }, { capture: true });
   }
   return state;
}

function sharedState()
{
   const state = globalThis[STATE_SYMBOL] ?? createState();
   if (state.protocolVersion !== PROTOCOL_VERSION) {
      throw new Error("incompatible Oxide WebGPU device-session protocol");
   }
   return state;
}

const MODULE_STATE = sharedState();

export function acquireOxideWebGpuDeviceSession()
{
   const state = sharedState();
   if (state.closed) {
      throw new Error("Oxide WebGPU page session is shut down");
   }
   if (state.moduleOwnerToken === null) {
      state.moduleOwnerToken = MODULE_TOKEN;
   } else if (state.moduleOwnerToken !== MODULE_TOKEN) {
      state.incompatibleModuleFailureCount += 1;
      throw new Error("Oxide WebGPU page session belongs to another compiled WASM module");
   }
   const ready = state.initializationTail;
   let finish;
   const finished = new Promise((resolve) => {
      finish = resolve;
   });
   const lease = {
      released: false,
      initializationFinished: false,
      ready,
      finish,
   };
   state.initializationTail = ready.then(() => finished);
   state.leases.add(lease);
   state.rendererLeaseCount += 1;
   state.pendingRendererInitializationCount += 1;
   return lease;
}

export function waitForOxideWebGpuDeviceInitialization(lease)
{
   if (!lease || lease.released) {
      return Promise.reject(new Error("Oxide WebGPU renderer lease is not live"));
   }
   // Browsers compile the pipelines of the next renderer on the queue that also
   // presents, so a frame still on its way would freeze the page until then.
   return lease.ready.then((drewFrame) => drewFrame ? framePresented() : undefined).then(() => {
      if (lease.released || sharedState().closed) {
         throw new Error("Oxide WebGPU renderer cannot initialize after release or page shutdown");
      }
   });
}

export function completeOxideWebGpuDeviceInitialization(lease)
{
   const state = sharedState();
   if (!lease || lease.released) {
      throw new Error("Oxide WebGPU renderer lease is not live");
   }
   finishInitialization(state, lease, true);
}

export function releaseOxideWebGpuDeviceSession(lease)
{
   if (!lease || lease.released) {
      return;
   }
   finishInitialization(MODULE_STATE, lease, false);
   lease.released = true;
   MODULE_STATE.leases.delete(lease);
   MODULE_STATE.rendererLeaseCount = Math.max(0, MODULE_STATE.rendererLeaseCount - 1);
}

// Observe only the device wgpu configured on this canvas. The browser keeps
// the promise reaction alive through loss. Its token owns no GPU resources.
export function observeOxideWebGpuDevice(canvas)
{
   const status = { live: false };
   const lost = canvas.getContext("webgpu")?.getConfiguration?.()?.device?.lost;
   if (lost) {
      status.live = true;
      lost.then(() => { status.live = false; });
   }
   return status;
}

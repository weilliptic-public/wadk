import { Runtime } from '@weilliptic/weil-sdk-asc/assembly/runtime'
import { Result } from '@weilliptic/weil-sdk-asc/assembly/result'
import { Box } from '@weilliptic/weil-sdk-asc/assembly/primitives'
import { WeilError } from '@weilliptic/weil-sdk-asc/assembly/error'

@json
export class CrossCounterAppletState {
  constructor() {}

  fetch_counter_from(appletId: string): Result<Box<u64>, WeilError> {
    return Runtime.callApplet<u64>(appletId, 'get_count')
  }

  increment_counter_of(appletId: string): Result<Box<bool>, WeilError> {
    return Runtime.callApplet<bool>(appletId, 'increment')
  }
}

@json
export class CrossAppletArgs {
  applet_id: string

  constructor() {
    this.applet_id = ''
  }
}

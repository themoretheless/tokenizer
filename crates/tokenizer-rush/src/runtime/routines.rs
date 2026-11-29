use super::*;
use crate::RoutineId;
impl<'s> Runtime<'_, 's> {
    pub(super) fn call_routine(
        &mut self,
        id: RoutineId,
        args: Cow<'_, [Value<'s>]>,
        span: Span,
    ) -> Result<Value<'s>> {
        thread_local! { static CACHE:RefCell<HashMap<RoutineId,Rc<Closure<'static>>>>=RefCell::default(); }
        let spec = id.spec();
        let f = CACHE.with(|cache| {
            if let Some(f) = cache.borrow().get(&id) {
                return Ok(f.clone());
            }
            // The generated program contains a declaration followed by its name.
            // Its body always runs later, with the caller's limits and host state.
            let Value::Function(f) = evaluate(spec.source, 10_000)? else {
                unreachable!()
            };
            let mut f = (*f).clone();
            f.module = Some(spec.module);
            let f = Rc::new(f);
            cache.borrow_mut().insert(id, f.clone());
            Ok(f)
        })?;
        self.sources.insert(Some(spec.module), spec.source);
        if id.returns_sequence() {
            let mut inputs = vec![Value::Function(f)];
            inputs.extend_from_slice(&args);
            linq::Engine::pull(self, linq::PullOp::Deferred, &inputs, span)
        } else {
            self.call_user(f, args, span)
        }
    }
}

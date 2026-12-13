;; ddt: the native library (ddt-native), loaded once.
(#%require-dylib "libddt_native"
                 (only-in term-spawn
                          term-key!
                          term-mouse!
                          term-paste!
                          term-write!
                          term-resize!
                          term-take-dirty!
                          term-exit-code
                          term-cursor
                          term-runs
                          term-kill!
                          term-scroll!
                          term-scroll-offset
                          term-wheel-mode
                          term-title
                          term-take-request!
                          term-take-clipboard!
                          ddt-request-host!))

(provide term-spawn
         term-key!
         term-mouse!
         term-paste!
         term-write!
         term-resize!
         term-take-dirty!
         term-exit-code
         term-cursor
         term-runs
         term-kill!
         term-scroll!
         term-scroll-offset
         term-wheel-mode
         term-title
         term-take-request!
         term-take-clipboard!
         ddt-request-host!)

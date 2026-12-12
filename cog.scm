(define package-name 'ddt)
(define version "0.1.0")

(define dependencies '())

;; The native library (ddt-native): the PTY and the VT100 screen. forge
;; builds it with cargo-steel-lib into $STEEL_HOME/native.
(define dylibs '((#:name "ddt-native" #:workspace-root "." #:subdir "crates/ddt-native")))

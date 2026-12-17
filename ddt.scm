;; ddt: a drop-down terminal for Helix.
;;
;; A-k drops a terminal running your shell over the editor, a third of the
;; screen tall; A-k again grows it a third at a time, A-j shrinks it, and
;; from a third hides it (the shell keeps running). A-\ moves the focus
;; between the terminal and the editor while the terminal stays up.
;; Drag the mouse over the terminal to copy text to the clipboard; A-v
;; pastes the clipboard into it.
;;
;; Load from init.scm:
;;   (require "ddt/ddt.scm")
;; Optional configuration (these are the defaults):
;;   (ddt-configure! #:key #f             ; a key that shows/hides it, e.g. "C-\\"
;;                   #:position 'bottom   ; 'bottom | 'top | 'left | 'right
;;                   #:height 1           ; opening size, in thirds (1-3): of the
;;                                        ; height, or of the width on a side
;;                   #:shell #f           ; argv, e.g. '("zsh" "-l"); #f: $SHELL
;;                   #:keys (hash 'new "A-t" 'next "A-l" 'prev "A-h"
;;                                'grow "A-k" 'shrink "A-j" 'focus "A-\\"
;;                                'scroll-up "S-pageup" 'scroll-down "S-pagedown"
;;                                'paste "A-v"))
;;
;; Other plugins can add terminal profiles (ddt-register-profile!): A-k
;; opens the terminal of the first active profile, e.g. a shell
;; in a dev container while its editor is open.

(require "helix/misc.scm")
(require "helix/editor.scm")
(require "helix/static.scm")
(require "helix/keymaps.scm")
(require-builtin helix/components)
(require-builtin helix/core/text as text.)
(require (prefix-in helix. "helix/commands.scm"))

(require "ddt/native.scm")
(require "ddt/keyspec.scm")
(require "ddt/view.scm")

(provide ddt-toggle
         ddt-focus
         ddt-new
         ddt-next
         ddt-prev
         ddt-grow
         ddt-shrink
         ddt-close
         ddt-send
         ddt-configure!
         ddt-register-profile!
         ddt-toggle-profile!
         ddt-set-delegate!
         ddt-open-fullscreen!
         ddt-request-host!)

;; ---------------------------------------------------------------------------
;; Configuration

(define *key* #f)
(define *key-spec* #f)
(define *position* 'bottom)
(define *start-height* 1)
(define *shell* #f)
;; The pane's height in thirds of the screen (1-3).
(define *thirds* 1)

(define DEFAULT-KEYS
  (hash 'new
        "A-t"
        'next
        "A-l"
        'prev
        "A-h"
        'grow
        "A-k"
        'shrink
        "A-j"
        'focus
        "A-\\"
        'scroll-up
        "S-pageup"
        'scroll-down
        "S-pagedown"
        'paste
        "A-v"))

;; action symbol -> key string, and action symbol -> parsed key
(define *key-strings* (hash))
(define ALL-ACTIONS '(new next prev grow shrink focus scroll-up scroll-down paste))
(define *pane-keys* '())

;; The keys that also work outside the pane: Helix binds them in the editor,
;; and the full-screen view catches them.
(define GLOBAL-ACTIONS '(grow shrink focus))

(define (set-pane-keys! keys)
  (set! *key-strings*
        (foldl (lambda (action h)
                 (hash-insert h action (or (hash-try-get keys action) (hash-ref DEFAULT-KEYS action))))
               (hash)
               ALL-ACTIONS))
  (set! *pane-keys*
        (map (lambda (action) (cons action (parse-key (hash-ref *key-strings* action))))
             ALL-ACTIONS)))

(set-pane-keys! (hash))

(define *started?* #f)

;;@doc
;; Configure ddt (all keys optional). #:keys only needs the keys you change.
(define (ddt-configure! #:key [key *key*]
                        #:position [position *position*]
                        #:height [height *start-height*]
                        #:shell [shell *shell*]
                        #:keys [keys (hash)])
  (unless (member position '(bottom top left right))
    (error "ddt-configure!: #:position must be 'bottom, 'top, 'left or 'right" position))
  (set! *key* key)
  (set! *key-spec* (and key (parse-key key)))
  (set! *position* position)
  (set! *start-height* (max 1 (min 3 height)))
  (set! *thirds* *start-height*)
  (set! *shell* shell)
  (set-pane-keys! keys)
  ;; Called after start-up: bind the new keys now.
  (when *started?*
    (bind-keys!)))

(define (bind-keys!)
  (let* ([pairs (append (if *key* (list (cons *key* ":ddt-toggle")) '())
                        (map (lambda (action)
                               (cons (hash-ref *key-strings* action)
                                     (string-append ":ddt-" (symbol->string action))))
                             GLOBAL-ACTIONS))]
         [binding (foldl (lambda (pr h)
                           (foldl (lambda (k h2) (hash-insert h2 k (cdr pr))) h (helix-key-strings (car pr))))
                         (hash)
                         pairs)])
    (add-global-keybinding (hash "normal" binding "insert" binding "select" binding))))

;; ---------------------------------------------------------------------------
;; Helpers

(define (env name)
  (let ([r (maybe-get-env-var name)])
    (if (Ok? r) (Ok->value r) #f)))

(define (non-empty s)
  (and (string? s) (> (string-length s) 0) s))

(define (basename path)
  (let ([parts (filter non-empty (split-many path "/"))])
    (if (null? parts) path (last parts))))

(define (as-list v)
  (if (vector? v) (vector->list v) v))

(define (error-text err)
  (let* ([s (cond
              [(string? err) err]
              [(error-object? err) (error-object-message err)]
              [else (to-string err)])]
         [n (string-length s)])
    (if (and (>= n 2) (starts-with? s "\"") (ends-with? s "\""))
        (substring s 1 (- n 1))
        s)))

(define (truncate s n)
  (if (> (string-length s) n)
      (string-append (substring s 0 (- n 1)) "…")
      s))

(define (index-of x lst)
  (let loop ([l lst]
             [i 0])
    (cond
      [(null? l) #f]
      [(eq? (car l) x) i]
      [else (loop (cdr l) (+ i 1))])))

;; ---------------------------------------------------------------------------
;; Profiles: what a new terminal runs, and when.

;; name: string; label: tab label (#f: the program's name); argv: thunk ->
;; list of strings; active?: thunk; cwd: thunk -> directory or "".
(struct Profile (name label argv active? cwd))

(define (shell-argv)
  (or *shell* (list (or (non-empty (env "SHELL")) "/bin/sh"))))

(define HOST
  (Profile "host"
           #f
           shell-argv
           (lambda () #t)
           (lambda () (get-helix-cwd))))

;; Most recently registered first; the host profile is the fallback.
(define *profiles* '())

;;@doc
;; Add a kind of terminal. While (active?) is true, A-k opens
;; this profile's terminal instead of a host shell. argv is a thunk that
;; returns the command (a list of strings) for a new terminal.
(define (ddt-register-profile! name
                               #:argv [argv #f]
                               #:active? [active? (lambda () #t)]
                               #:label [label name]
                               #:cwd [cwd (lambda () "")])
  (unless argv
    (error "ddt-register-profile!: #:argv is required" name))
  (set! *profiles*
        (cons (Profile name label argv active? cwd)
              (filter (lambda (p) (not (equal? (Profile-name p) name))) *profiles*))))

(define (find-profile name)
  (if (equal? name "host")
      HOST
      (let loop ([ps *profiles*])
        (cond
          [(null? ps) #f]
          [(equal? (Profile-name (car ps)) name) (car ps)]
          [else (loop (cdr ps))]))))

(define (active-profile)
  (let loop ([ps *profiles*])
    (cond
      [(null? ps) HOST]
      [((Profile-active? (car ps))) (car ps)]
      [else (loop (cdr ps))])))

;; ---------------------------------------------------------------------------
;; Sessions: the terminals behind the pane's tabs. Hidden ones keep running.

(struct Session (term profile name idle) #:mutable)

(define *sessions* '())
(define *active* #f)
(define *shown?* #f)
;; Whether the pane takes the keys. Unfocused, it stays on screen and passes
;; keys and clicks outside it on to the editor.
(define *focused?* #f)
;; Where the terminal was last drawn (for the mouse and the cursor).
(define *pane-area* #f)
(define *term-area* #f)

(define (session-label s)
  (let* ([p (Session-profile s)]
         [title (non-empty (term-title (Session-term s)))]
         [base (or title (Session-name s))])
    (truncate (if (eq? p HOST) base (string-append "◆ " base)) 24)))

(define (spawn-session! profile)
  (with-handler
   (lambda (err)
     (set-error! (string-append "ddt: the terminal couldn't be started: " (error-text err)))
     #f)
   (let ([argv (as-list ((Profile-argv profile)))])
     (if (or (not argv) (null? argv))
         (begin
           (set-error! "ddt: nothing to run for this terminal")
           #f)
         (let* ([t (term-spawn argv 10 80 (or ((Profile-cwd profile)) "") '())]
                [s (Session t profile (or (Profile-label profile) (basename (car argv))) 0)])
           (set! *sessions* (append *sessions* (list s)))
           (poll-session! s)
           s)))))

(define (last-of-profile profile)
  (let loop ([ss (reverse *sessions*)])
    (cond
      [(null? ss) #f]
      [(eq? (Session-profile (car ss)) profile) (car ss)]
      [else (loop (cdr ss))])))

(define (remove-session! s)
  (set! *sessions* (filter (lambda (x) (not (eq? x s))) *sessions*))
  (when (eq? s *active*)
    (set! *active*
          (or (last-of-profile (Session-profile s))
              (if (null? *sessions*) #f (last *sessions*))))
    (unless *active*
      (hide-pane!))))

;; Fast while output flows in the terminal on screen, slower when idle or
;; hidden. Every callback makes Helix redraw.
(define (poll-session! s)
  (define t (Session-term s))
  (define code (term-exit-code t))
  (cond
    [code (remove-session! s)]
    [else
     (if (term-take-dirty! t)
         (set-Session-idle! s 0)
         (set-Session-idle! s (+ 1 (Session-idle s))))
     (let ([copied (term-take-clipboard! t)])
       (when copied
         (set-register! #\+ (list copied))))
     ;; Host requests from a program in the pane aren't for us: drop them.
     (term-take-request! t)
     (enqueue-thread-local-callback-with-delay
      (cond
        [(not (and *shown?* (eq? s *active*))) 250]
        [(< (Session-idle s) 30) 16]
        [else 100])
      (lambda () (poll-session! s)))]))

;; ---------------------------------------------------------------------------
;; The pane

;; Helix's statusline and message line: a full-screen pane at the bottom
;; leaves them uncovered while the editor has the focus.
(define EDITOR-STATUS-ROWS 2)

(define (pane-height h)
  (if (>= *thirds* 3)
      h
      (min h (max 3 (quotient (* h *thirds*) 3)))))

;; 'left and 'right: a pane beside the editor, sized in thirds of the width.
(define (side?)
  (member *position* '(left right)))

(define (right?)
  (equal? *position* 'right))

;; Beside the editor, the pane is a third of the width (two thirds, ...)
;; the editor and forest leave; never narrower than this.
(define MIN-PANE-WIDTH 20)

(define (pane-width w)
  (min w (max MIN-PANE-WIDTH (quotient (* w *thirds*) 3))))

;; forest's file tree, when it is open on the pane's side, keeps the
;; screen's edge: the pane goes next to it. forest's functions are reached
;; through init.scm's environment (ddt doesn't need forest), looked up once.
(define *forest-probe* #f)

;; forest's width on the pane's side, or 0.
(define (forest-width)
  (unless *forest-probe*
    (set! *forest-probe*
          (with-handler
           (lambda (_) 'none)
           (eval-string
            "(lambda (side) (if (and (forest-snacks-active?) (equal? (forest-snacks-side) side)) (forest-snacks-width) 0))"))))
  (if (and (side?) (procedure? *forest-probe*))
      (with-handler (lambda (_) 0) (*forest-probe* *position*))
      0))

(define (pane-area rect)
  (let* ([h (area-height rect)]
         [lift (if (and (>= *thirds* 3) (not *focused?*) (not (equal? *position* 'top))) EDITOR-STATUS-ROWS 0)]
         [ph (max 1 (min (pane-height h) (- h lift)))])
    (cond
      [(and (side?) (< *thirds* 3))
       (let* ([w (area-width rect)]
              [fw (min (forest-width) (- w 1))]
              [pw (pane-width (- w fw))])
         (area (if (right?) (- (+ (area-x rect) w) fw pw) (+ (area-x rect) fw)) (area-y rect) pw h))]
      [(side?) (area (area-x rect) (area-y rect) (area-width rect) ph)]
      [else
       (area (area-x rect)
             (if (equal? *position* 'top)
                 (area-y rect)
                 (+ (area-y rect) (- h ph lift)))
             (area-width rect)
             ph)])))

;; Below full screen, the editor gives up the pane's rows (Helix's editor
;; clipping), so the terminal sits beside it instead of over it: nothing of
;; the editor is hidden, its statusline and key menus included.
(define *clip* 0)

(define (editor-clip rect)
  (cond
    [(not (and *shown?* *active* (< *thirds* 3))) 0]
    [(side?) (pane-width (- (area-width rect) (forest-width)))]
    [else (pane-height (area-height rect))]))

;; Beside the editor, forest (on the same side) sets the editor's clip on
;; that side to its own width every time it draws; the pane, drawn after
;; it (raise-pane!), adds its width each time too.
(define (set-clip! n)
  (cond
    [(right?) (set-editor-clip-right! (+ (forest-width) n))]
    [(side?) (set-editor-clip-left! (+ (forest-width) n))]
    [else void])
  (unless (= n *clip*)
    (set! *clip* n)
    (unless (side?)
      (set-editor-clip-top! (if (equal? *position* 'top) n 0))
      (set-editor-clip-bottom! (if (equal? *position* 'top) 0 n)))
    ;; The editor was already drawn with the old clip this frame.
    (enqueue-thread-local-callback (lambda () (helix.redraw)))))

;; Beside the editor (below full screen), a rule down the pane's edge
;; parts the terminal from the editor.
(define (side-rule?)
  (and (side?) (< *thirds* 3)))

;; The terminal part of the pane: all but the title row, which sits on the
;; edge next to the editor, and the side rule.
(define (term-area p)
  (let ([rule (if (side-rule?) 1 0)])
    (area (+ (area-x p) (if (right?) rule 0))
          (if (equal? *position* 'top) (area-y p) (+ 1 (area-y p)))
          (max 1 (- (area-width p) rule))
          (max 1 (- (area-height p) 1)))))

(define (draw-side-rule! buf p)
  (let ([x (if (right?) (area-x p) (+ (area-x p) (area-width p) -1))]
        [style (theme-scope-ref "ui.window")])
    (frame-set-string! buf x (area-y p) (if (right?) "┌" "┐") style)
    (let loop ([y (+ 1 (area-y p))])
      (when (< y (+ (area-y p) (area-height p)))
        (frame-set-string! buf x y "│" style)
        (loop (+ y 1))))))

(define (title-row p)
  (if (equal? *position* 'top)
      (+ (area-y p) (- (area-height p) 1))
      (area-y p)))

;; Below this width, the title row leaves out the focus key's hint.
(define NARROW-PANE 60)

;; The title row is a rule in the colour of Helix's split borders, with the
;; tabs set into it: the editor's statusline stays the only bar on screen.
;; While the terminal has the focus, its tab is highlighted.
(define (draw-title! buf p)
  (let* ([y (title-row p)]
         [x0 (area-x p)]
         [w (area-width p)]
         [rule (theme-scope-ref "ui.window")]
         [muted (theme-scope-ref "ui.text.inactive")]
         [text (theme-scope-ref "ui.text")]
         [selected (theme-scope-ref "ui.statusline.select")]
         [scroll (if *active* (term-scroll-offset (Session-term *active*)) 0)]
         [right (string-append " "
                               (if (> scroll 0)
                                   (string-append "history -" (number->string scroll) " · ")
                                   "")
                               (number->string *thirds*)
                               ;; A narrow pane keeps its room for the tabs.
                               (if (< w NARROW-PANE)
                                   "/3 "
                                   (string-append "/3 · "
                                                  (hash-ref *key-strings* 'focus)
                                                  (if *focused?* " editor " " terminal "))))]
         [right-x (max x0 (- (+ x0 w) (string-length right) 2))])
    (frame-set-string! buf x0 y (make-string w #\─) rule)
    (let loop ([ss *sessions*]
               [i 1]
               [x (+ x0 2)])
      (unless (null? ss)
        (let* ([s (car ss)]
               [label (string-append " " (number->string i) " " (session-label s) " ")])
          (when (< (+ x (string-length label)) (- right-x 1))
            (frame-set-string! buf
                               x
                               y
                               label
                               (cond
                                 [(not (eq? s *active*)) muted]
                                 [*focused?* selected]
                                 [else text]))
            (loop (cdr ss) (+ i 1) (+ x (string-length label) 1))))))
    (frame-set-string! buf right-x y right muted)))

(define (render-pane _state rect buf)
  (set-clip! (if (steps-aside?) 0 (editor-clip rect)))
  (when (and *active* (not (steps-aside?)))
    (let* ([p (pane-area rect)]
           [r (term-area p)])
      (set! *pane-area* p)
      (set! *term-area* r)
      (buffer/clear buf p)
      (draw-title! buf p)
      (when (side-rule?)
        (draw-side-rule! buf p))
      (draw-term! (Session-term *active*) r buf))))

(define (cursor-pane _state _rect)
  (if (and *active* *term-area* *focused?*)
      (term-cursor-at (Session-term *active*) *term-area*)
      #f))

(define (pane-action event)
  (let loop ([ks *pane-keys*])
    (cond
      [(null? ks) #f]
      [(key-matches? (cdr (car ks)) event) (car (car ks))]
      [else (loop (cdr ks))])))

;; The command for a key that works everywhere (A-k, A-j, A-\, the toggle
;; key), or #f.
(define (global-command event)
  (if (and *key-spec* (key-matches? *key-spec* event))
      ddt-toggle
      (let ([action (pane-action event)])
        (cond
          [(equal? action 'grow) ddt-grow]
          [(equal? action 'shrink) ddt-shrink]
          [(equal? action 'focus) ddt-focus]
          [else #f]))))

;; Mouse selection: a drag over the terminal selects text (unless the
;; program there takes the mouse itself), and letting go copies it to the
;; clipboard. *sel-anchor*: the cell the drag started on, while dragging.
(define *sel-anchor* #f)

(define (program-mouse? t)
  (equal? (term-wheel-mode t) "report"))

;; The terminal cell under the mouse, as (row . col); outside the terminal,
;; the nearest one (term-select! clamps).
(define (mouse-cell event)
  (cons (- (event-mouse-row event) (area-y *term-area*)) (- (event-mouse-col event) (area-x *term-area*))))

(define (start-selection! t event)
  (term-select-clear! t)
  (set! *sel-anchor* (mouse-cell event)))

;; A drag (kind 6) extends the selection, the release (kind 3) copies it.
(define (selection-mouse! t event kind)
  (let ([cell (mouse-cell event)])
    (term-select! t (car *sel-anchor*) (cdr *sel-anchor*) (car cell) (cdr cell))
    (when (equal? kind 3)
      (set! *sel-anchor* #f)
      (copy-selection! t))))

(define (copy-selection! t)
  (let ([text (term-selection-text t)])
    (when text
      (set-register! #\+ (list text))
      (set-status! (string-append "ddt: copied " (number->string (string-length text)) " characters")))))

;; Paste Helix's clipboard (the + register) into the terminal, as a
;; bracketed paste when the program asked for one.
(define (paste-clipboard! t)
  (let ([values (register->value #\+)])
    (if (or (null? values) (equal? values '("")))
        (set-status! "ddt: the clipboard is empty")
        (term-paste! t (string-join values "\n")))))

(define (scroll-page! t up?)
  (let ([n (max 1 (quotient (if *term-area* (area-height *term-area*) 10) 2))])
    (term-scroll! t (if up? n (- 0 n)))))

(define (handle-pane-event _state event)
  (cond
    [(not *active*) event-result/ignore]
    [*focused?* (handle-focused-event (Session-term *active*) event)]
    [else (handle-unfocused-event (Session-term *active*) event)]))

(define (handle-focused-event t event)
  (set-Session-idle! *active* 0)
  (cond
    [(paste-event? event)
     (term-paste! t (paste-event-string event))
     event-result/consume]
    [(mouse-event? event)
     (let ([kind (event-mouse-kind event)])
       (cond
         ;; A drag that started on the terminal goes on wherever the mouse is.
         [(and *sel-anchor* (member kind '(3 6)))
          (selection-mouse! t event kind)
          event-result/consume]
         [(not (mouse-in-rect? event *pane-area*))
          ;; A click on the editor gives it the focus, and the click.
          (if (and kind (<= kind 2))
              (begin
                (set! *focused?* #f)
                event-result/ignore)
              event-result/consume)]
         [else
          (cond
            [(equal? kind 11) (wheel! t *term-area* event #t)]
            [(equal? kind 10) (wheel! t *term-area* event #f)]
            [(and (equal? kind 0) (mouse-in-rect? event *term-area*) (not (program-mouse? t)))
             (start-selection! t event)]
            [else (forward-mouse! t *term-area* event)])
          event-result/consume]))]
    [(key-event? event)
     (let ([cmd (global-command event)])
       (if cmd
           (cmd)
           (let ([action (pane-action event)])
             (cond
               [(equal? action 'new) (ddt-new)]
               [(equal? action 'next) (ddt-next)]
               [(equal? action 'prev) (ddt-prev)]
               [(equal? action 'scroll-up) (scroll-page! t #t)]
               [(equal? action 'scroll-down) (scroll-page! t #f)]
               [(equal? action 'paste) (paste-clipboard! t)]
               [else (forward-key! t event)]))))
     event-result/consume]
    [else event-result/consume]))

;; Helix draws its key menus (Space, g, ...) under every plugin's components,
;; so an unfocused pane would cover them. Nothing tells a plugin a menu is
;; open: the pane watches the keys that open Helix's default menus and steps
;; aside until a command runs, a character is typed or Esc closes the menu.
;; Z's menu stays open across commands, until Esc.
(define MENU-KEYS (map parse-key '("space" "g" "z" "m" "[" "]" "C-w")))
(define STICKY-MENU-KEYS (map parse-key '("Z")))
(define ESC (parse-key "esc"))
(define *menu-open?* #f)
(define *sticky-menu?* #f)
;; Commands that read the next keys themselves (f x, r x, mi w, ...): those
;; keys are characters, not menus.
(define READS-KEYS
  (hash "find_next_char" 1 "find_till_char" 1 "find_prev_char" 1 "till_prev_char" 1
        "extend_next_char" 1 "extend_till_char" 1 "extend_prev_char" 1 "extend_till_prev_char" 1
        "replace" 1 "select_register" 1 "insert_register" 1
        "select_textobject_around" 1 "select_textobject_inner" 1
        "surround_add" 1 "surround_delete" 1 "surround_replace" 2 "copy_between_registers" 2))
;; Of those, the ones that show a menu of their own while they wait.
(define SHOWS-MENU '("select_textobject_around" "select_textobject_inner" "select_register" "insert_register"))
(define *keys-to-skip* 0)

(define (close-menu!)
  (set! *keys-to-skip* 0)
  (set! *menu-open?* #f)
  (set! *sticky-menu?* #f))

(define (any-key-matches? specs event)
  (and (not (null? specs))
       (or (key-matches? (car specs) event) (any-key-matches? (cdr specs) event))))

(define (watch-editor-key! event)
  (cond
    [(> *keys-to-skip* 0)
     (set! *keys-to-skip* (- *keys-to-skip* 1))
     (when (= *keys-to-skip* 0)
       (set! *menu-open?* #f))]
    [(key-matches? ESC event) (close-menu!)]
    [(or *menu-open?* *sticky-menu?*) void]
    [(any-key-matches? MENU-KEYS event) (set! *menu-open?* #t)]
    [(any-key-matches? STICKY-MENU-KEYS event) (set! *sticky-menu?* #t)]
    [else void]))

(define (menu-open?)
  (and (not *focused?*) (or *menu-open?* *sticky-menu?*)))

;; Whether the pane steps aside for a menu: beside the editor, Helix keeps
;; its menus in the editor's part of the screen, so the pane is in their
;; way only at full screen.
(define (steps-aside?)
  (and (menu-open?) (or (not (side?)) (>= *thirds* 3))))

(register-hook 'post-command
               (lambda (name)
                 (when (panel-command? name)
                   (set! *focused?* #f)
                   (raise-pane!))
                 (set! *keys-to-skip* (or (hash-try-get READS-KEYS name) 0))
                 (set! *menu-open?* (and (member name SHOWS-MENU) #t))))
(register-hook 'post-insert-char (lambda (_char) (set! *menu-open?* #f)))

;; Unfocused, the pane keeps only the mouse over it: a click there focuses it.
(define (handle-unfocused-event t event)
  (when (key-event? event)
    (watch-editor-key! event))
  (when (mouse-event? event)
    (close-menu!))
  (if (and (mouse-event? event) (mouse-in-rect? event *pane-area*))
      (let ([kind (event-mouse-kind event)])
        (cond
          [(equal? kind 11) (wheel! t *term-area* event #t)]
          [(equal? kind 10) (wheel! t *term-area* event #f)]
          [(and kind (<= kind 2))
           (set! *focused?* #t)
           (when (mouse-in-rect? event *term-area*)
             (if (and (equal? kind 0) (not (program-mouse? t)))
                 (start-selection! t event)
                 (forward-mouse! t *term-area* event)))]
          [else void])
        event-result/consume)
      event-result/ignore))

(define (pane-component)
  (new-component! "ddt-pane" 'pane render-pane (hash "handle_event" handle-pane-event "cursor" cursor-pane)))

(define (show-pane!)
  (unless *shown?*
    (set! *shown?* #t)
    (push-component! (pane-component))))

;; Side panels of other plugins (forest's file tree) are drawn down to the
;; bottom of the screen, over a pane opened before them. After their
;; commands, the pane goes back on top. Not after every command: the pane
;; would then cover pickers and prompts. Keys still reach the panels while
;; the pane is unfocused.
(define STAY-ABOVE '("forest-"))

(define (raise-pane!)
  (when *shown?*
    (pop-last-component-by-name! "ddt-pane")
    (push-component! (pane-component))))

(define (panel-command? name)
  (and (string? name)
       (let loop ([ps STAY-ABOVE])
         (and (not (null? ps))
              (or (starts-with? name (car ps)) (loop (cdr ps)))))))

(define (hide-pane!)
  (when *shown?*
    (set! *shown?* #f)
    (set! *focused?* #f)
    (set! *sel-anchor* #f)
    (close-menu!)
    (set-clip! 0)
    (pop-last-component-by-name! "ddt-pane")))

;; Show `profile`'s terminal: the current one if it is of that profile, else
;; its most recent, else a new one. focus?: give it the keys.
(define (show-profile! profile focus?)
  (let ([s (or (and *active* (eq? (Session-profile *active*) profile) *active*)
               (last-of-profile profile)
               (spawn-session! profile))])
    (when s
      (set! *active* s)
      (when focus?
        (set! *focused?* #t))
      (show-pane!))))

;; ---------------------------------------------------------------------------
;; Commands

(define *delegate* #f)

;;@doc
;; Hand the opening of the terminal to `thunk` instead (#f: back to ddt),
;; e.g. to ask the editor this one runs inside for its terminal.
(define (ddt-set-delegate! thunk)
  (set! *delegate* thunk))

;;@doc
;; Show or hide the terminal.
(define (ddt-toggle)
  (cond
    [*delegate* (*delegate*)]
    [*shown?* (hide-pane!)]
    [else (show-profile! (active-profile) #t)]))

;; Open the terminal at its opening height, focused.
(define (open-pane!)
  (if *delegate*
      (*delegate*)
      (begin
        (set! *thirds* *start-height*)
        (show-profile! (active-profile) #t))))

;;@doc
;; Move the focus between the terminal and the editor; the terminal stays
;; up. Opens the terminal when it is hidden.
(define (ddt-focus)
  (close-menu!)
  (if *shown?*
      (set! *focused?* (not *focused?*))
      (open-pane!))
  void)

;;@doc
;; Show or hide the terminal of profile `name` (see ddt-register-profile!).
(define (ddt-toggle-profile! name)
  (let ([p (find-profile name)])
    (cond
      [(not p) (set-error! (string-append "ddt: no terminal profile " name))]
      [(and *shown?* *active* (eq? (Session-profile *active*) p)) (hide-pane!)]
      [else (show-profile! p #t)])))

;;@doc
;; Open another terminal (a new tab).
(define (ddt-new)
  (let ([s (spawn-session! (if *active* (Session-profile *active*) (active-profile)))])
    (when s
      (set! *active* s)
      (set! *focused?* #t)
      (show-pane!))))

(define (cycle! step)
  (if (null? *sessions*)
      (ddt-toggle)
      (let* ([n (length *sessions*)]
             [i (or (index-of *active* *sessions*) 0)])
        (set! *active* (list-ref *sessions* (modulo (+ i step n) n)))
        (show-pane!))))

;;@doc
;; Switch to the next terminal tab.
(define (ddt-next)
  (cycle! 1))

;;@doc
;; Switch to the previous terminal tab.
(define (ddt-prev)
  (cycle! -1))

;;@doc
;; Open the terminal, or make it a third taller (up to the full screen).
(define (ddt-grow)
  (if *shown?*
      (set! *thirds* (min 3 (+ *thirds* 1)))
      (open-pane!))
  void)

;;@doc
;; Make the terminal a third shorter; from a third, hide it.
(define (ddt-shrink)
  (cond
    [(not *shown?*) void]
    [(<= *thirds* 1) (hide-pane!)]
    [else (set! *thirds* (- *thirds* 1))])
  void)

;;@doc
;; End the current terminal.
(define (ddt-close)
  (when *active*
    (term-kill! (Session-term *active*)))
  void)

;; The primary selection, or the cursor's line when nothing is selected.
(define (text-to-send)
  (let ([sel (current-highlighted-text!)])
    (if (> (string-length sel) 1)
        sel
        (let ([rope (editor->text (editor->doc-id (editor-focus)))])
          (text.rope->string (text.rope->line rope (get-current-line-number)))))))

;;@doc
;; Send the selection (or the current line) to the terminal and run it. The
;; focus stays where it is.
(define (ddt-send)
  (let* ([text (text-to-send)]
         [text (if (ends-with? text "\n") text (string-append text "\n"))])
    (unless *shown?*
      (show-profile! (if *active* (Session-profile *active*) (active-profile)) #f))
    (when *active*
      (term-write! (Session-term *active*) text))
    void))

;; ---------------------------------------------------------------------------
;; Full screen: a program drawn over the whole editor until it exits (dev.hx
;; runs the container's editor this way). A-k, A-j and A-\ still reach ddt.

(struct FullView (term on-exit on-request idle rect) #:mutable)

(define (render-full state rect buf)
  (set-FullView-rect! state rect)
  (draw-term! (FullView-term state) rect buf))

(define (cursor-full state rect)
  (term-cursor-at (FullView-term state) rect))

(define (handle-full-event state event)
  (define t (FullView-term state))
  (define r (FullView-rect state))
  (cond
    [(paste-event? event) (term-paste! t (paste-event-string event))]
    [(mouse-event? event)
     (let ([kind (event-mouse-kind event)])
       (cond
         [(equal? kind 11) (wheel! t r event #t)]
         [(equal? kind 10) (wheel! t r event #f)]
         [else (forward-mouse! t r event)]))]
    [(key-event? event)
     (let ([cmd (global-command event)])
       (if cmd
           (cmd)
           (forward-key! t event)))]
    [else void])
  (set-FullView-idle! state 0)
  event-result/consume)

(define (poll-full! state)
  (define t (FullView-term state))
  (define code (term-exit-code t))
  (cond
    [code
     (pop-last-component-by-name! "ddt-fullscreen")
     ((FullView-on-exit state) code)]
    [else
     (if (term-take-dirty! t)
         (set-FullView-idle! state 0)
         (set-FullView-idle! state (+ 1 (FullView-idle state))))
     (let ([copied (term-take-clipboard! t)])
       (when copied
         (set-register! #\+ (list copied))))
     (let ([req (term-take-request! t)])
       (when req
         ((FullView-on-request state) req)))
     (enqueue-thread-local-callback-with-delay (if (< (FullView-idle state) 30) 16 100)
                                               (lambda () (poll-full! state)))]))

;;@doc
;; Run argv full screen over the editor. on-exit gets the exit code;
;; on-request gets the names the program asks for with ddt-request-host!.
(define (ddt-open-fullscreen! argv on-exit #:on-request [on-request (lambda (_name) void)] #:cwd [cwd ""])
  (define state (FullView (term-spawn argv 24 80 cwd '()) on-exit on-request 0 #f))
  (push-component! (new-component! "ddt-fullscreen"
                                    state
                                    render-full
                                    (hash "handle_event" handle-full-event "cursor" cursor-full)))
  (poll-full! state))

;; ---------------------------------------------------------------------------
;; Start-up: delayed so init.scm's ddt-configure! has run first.

(enqueue-thread-local-callback-with-delay 500
                                          (lambda ()
                                            (set! *started?* #t)
                                            (bind-keys!)))

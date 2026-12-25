; SPDX-License-Identifier: GPL-3.0-only
; Random sprites, bitplanes and CLXCON masks. CLXDAT is read back to back
; for two scanlines, so the CPU trace shows when each bit appears.
; collisions.py assembles this with ROM, SIZE, AGA, NPLANES and WRITES.
LINE	equ	$50
COP	equ	$1000
PLANES	equ	$2000
SPRITES	equ	$3000

	org	ROM
	dc.l	$4000,start

rand	macro			; 16-bit LCG in D7
	mulu	#25173,d7
	add.w	#13849,d7
	move.w	d7,\1
	ror.w	#5,\1
	endm

waitline macro
.w\@	move.l	4(a6),d0
	and.l	#$1ff00,d0
	cmp.l	#(\1)<<8,d0
	bne.s	.w\@
	endm

start	move.b	#3,$bfe201
	move.b	#2,$bfe001
	lea	$dff000,a6
	move.w	#$7fff,d0
	move.w	d0,$9a(a6)
	move.w	d0,$9c(a6)
	move.w	d0,$96(a6)
	lea	COP,a1
	move.w	#$e0,d1
	move.l	#PLANES,d2
	moveq	#NPLANES-1,d3
.bpl	bsr	pointer
	dbf	d3,.bpl
	move.w	#$120,d1
	move.l	#SPRITES,d2
	moveq	#7,d3
.spr	bsr	pointer
	dbf	d3,.spr
	move.l	a1,a3		; WAIT and CLXCON of the scenario
	move.l	#$5001fffe,(a1)+
	move.l	#$00980000,(a1)+
	move.l	#$fffffffe,(a1)+
	move.l	#COP,$80(a6)
	move.w	#$2c81,$8e(a6)
	move.w	#$2cc1,$90(a6)
	move.w	#$24,$104(a6)
	move.w	#-40,$108(a6)
	move.w	#-40,$10a(a6)
	ifne	AGA
	move.w	#$c00,$106(a6)
	move.w	#$11,$10c(a6)
	move.w	#0,$1fc(a6)
	endc
	move.w	#$1234+WRITES*$30ed,d7
	move.w	d0,$88(a6)
	move.w	#$83a0,$96(a6)
	lea	$e(a6),a0
	lea	$98(a6),a2

scenario
	waitline LINE+4
	lea	PLANES,a1
	moveq	#NPLANES-1,d3
.plane	moveq	#19,d4
.word	rand	d1
	move.w	d1,(a1)+
	dbf	d4,.word
	lea	24(a1),a1
	dbf	d3,.plane
	lea	SPRITES,a1
	moveq	#7,d3
.sprite	rand	d1
	and.w	#$3f,d1
	add.w	#LINE<<8|$40,d1
	move.w	d1,(a1)+
	rand	d1
	and.w	#$81,d1
	add.w	#(LINE+1)<<8,d1
	move.w	d1,(a1)+
	rand	d1
	rand	d2
	and.w	d2,d1
	rand	d2
	and.w	d2,d1
	move.w	d1,(a1)+
	rand	d1
	and.w	d2,d1
	rand	d2
	and.w	d2,d1
	move.w	d1,(a1)+
	clr.l	(a1)+
	lea	52(a1),a1
	dbf	d3,.sprite
	rand	d1
	and.w	#$fe,d1
	or.w	#LINE<<8|1,d1
	move.w	d1,(a3)
	rand	d1
	move.w	d1,6(a3)
	rand	d1
	and.w	#$ff,d1
	move.w	d1,$102(a6)
	rand	d1
	and.w	#15,d1
	add.w	d1,d1
	lea	modes(pc),a1
	move.w	(a1,d1.w),d6
	move.w	d6,$100(a6)
	move.w	#$3c,d1
	tst.w	d6
	bmi.s	.hires
	move.w	#$38,d1
.hires	move.w	d1,$92(a6)
	move.w	#$d4,d1
	tst.w	d6
	bmi.s	.stop
	move.w	#$d0,d1
.stop	move.w	d1,$94(a6)
	rand	d5
	swap	d5
	rand	d5
	move.w	d5,$98(a6)
	ifne	AGA
	rand	d4
	move.w	d4,$10e(a6)
	rand	d4
	and.w	#$c2,d4
	or.w	#$c00,d4
	move.w	d4,$106(a6)
	endc
	waitline LINE-1
	rept	32
	rept	5
	move.w	(a0),d0
	endr
	ifne	WRITES
	move.w	d5,(a2)
	swap	d5
	endc
	endr
	bra	scenario

; D1 register, D2 address
pointer	move.w	d1,(a1)+
	swap	d2
	move.w	d2,(a1)+
	addq.w	#2,d1
	move.w	d1,(a1)+
	swap	d2
	move.w	d2,(a1)+
	addq.w	#2,d1
	add.l	#$40,d2
	rts

	ifne	AGA
modes	dc.w	$1201,$2200,$3201,$4200,$5201,$6200,$7201,$0211
	dc.w	$2600,$3600,$4600,$6600,$0610,$9200,$b200,$c600
	else
modes	dc.w	$1200,$2200,$3200,$4200,$5200,$6200,$1200,$2200
	dc.w	$2600,$3600,$4600,$5600,$6600,$9200,$b200,$c600
	endc
	org	ROM+SIZE-2
	dc.w	0

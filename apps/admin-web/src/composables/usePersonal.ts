import { inject, ref, type InjectionKey, type Ref } from 'vue'
import type { SessionUser } from '@/api/auth'

type Scope = SessionUser['personal']
export const personalKey: InjectionKey<Readonly<Ref<Scope>>> = Symbol('personal')
export const usePersonal = () => inject(personalKey, ref<Scope>())

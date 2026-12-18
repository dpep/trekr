module Hooks
  def define_hooks
    run_hook
  end
end

class Alpha
  extend Hooks

  def self.run_hook = :alpha
end

class Base
  extend Hooks

  def self.run_hook = :base
end

class Beta < Base
end

class Gamma < Base
end

class Delta < Alpha
end

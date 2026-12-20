module B
  extend ActiveSupport::Concern

  included do
    inc_hook
  end

  prepended do
    pre_hook
  end
end

module A
  extend ActiveSupport::Concern
  include B
end

class Inc
  def self.inc_hook; end
  def self.pre_hook; end
  include B
end

class Pre
  def self.inc_hook; end
  def self.pre_hook; end
  prepend B
end

class ViaPre
  def self.inc_hook; end
  def self.pre_hook; end
  prepend A
end

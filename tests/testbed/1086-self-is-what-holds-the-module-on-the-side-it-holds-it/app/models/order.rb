class Record
  def self.k_inc; end
  def self.k_cm; end
  def self.k_cls; end
  def self.k_nested; end
  def self.k_plain; end
  def self.k_block; end
  def self.k_ext; end
  def self.k_none; end
  def i_inst; end
  def i_direct; end
end

module Inner
  extend ActiveSupport::Concern
  module ClassMethods
    def inner_setup
      k_nested
    end
  end
end

module Outer
  extend ActiveSupport::Concern
  include Inner
  included do
    k_inc
  end
  class_methods do
    def cm_block
      k_block
    end
  end
  module ClassMethods
    def setup
      k_cm
    end
    class << self
      def meta
        k_cls
      end
    end
  end
  def inst
    i_inst
  end
end

module Plain
  def self.included(base)
    base.extend(ClassMethods)
  end
  module ClassMethods
    def psetup
      k_plain
    end
  end
end

module NoExtend
  module ClassMethods
    def x
      k_none
    end
  end
end

module Direct
  module ClassMethods
    def y
      i_direct
    end
  end
end

module Helpers
  module Finders
    def z
      k_ext
    end
  end
end

class Order < Record
  include Outer
  include Plain
  include NoExtend
  include Direct::ClassMethods
  extend Helpers::Finders
end
Order.setup
Order.inner_setup
Order.psetup
Order.new.inst
Order.cm_block
Order.new.y
Order.z

class Record
  def self.before_save(&block); end
  def i_cb; end
  def self.i_cb; end
end

module Hooked
  extend ActiveSupport::Concern
  included do
    before_save do
      i_cb
    end
  end
end

class Order
  include Hooked
end

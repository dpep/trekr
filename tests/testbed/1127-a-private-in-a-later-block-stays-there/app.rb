require "active_support/all"

module Leaky
  extend ActiveSupport::Concern

  included do
    private

    def hidden; end
  end

  def shown; end
end

class Host
  include Leaky

  ActiveSupport.on_load(:never) do
    private
  end
  def after_hook; end

  class_eval do
    protected
  end
  def after_eval; end

  RULE = -> { private }
  def after_lambda; end

  [1].each { private }
  def after_each; end
end

Host.new.shown
Host.new.hidden
Host.new.after_hook
Host.new.after_eval
Host.new.after_lambda
Host.new.after_each

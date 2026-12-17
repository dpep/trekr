class SessionsController < ActionController::Base
  def new = nil
  def destroy = nil

  def probe
    signin_path
    signout_path
  end
end
